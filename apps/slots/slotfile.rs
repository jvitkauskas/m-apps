// SPDX-License-Identifier: MIT
//! Firmware and its settings on the card, one file a slot, shared by every unit of the model:
//! /MBOOT/SLOTS/FM1/ or /MBOOT/SLOTS/SMK37/, each slot SLOTnnnn.SLT with its name as the long name, NAME.slt.
//!
//! A slot holds the firmware's part of the flash only: 0x4000 up to the key area at 0xFF000, and on the SMK-37 not its
//! Bluetooth and calibration sectors at 0xC0000-0xC1FFF. The boot area and the unit's own data are never in a slot,
//! and a load never writes them (as clean-flash's firmware scope). A 512-byte header says which of those sectors the
//! file holds, in order after it; the others are blank (all 0xFF).
//!
//! Header: "SLOT", format 1, board (1 FM-1, 2 SMK-37), header size (u16), sectors stored (u32), the flash chip's JEDEC
//! ID (u32), at 16 a bitmap of 256 bits (bit n: flash sector n is stored), at 48 the name (64 bytes, NUL-padded), at
//! 112 the CRC32 of the stored sectors, at 508 the CRC32 of the 508 bytes before it. Little-endian.
//!
//! Firmware packages (NAME.fwsc, short name ending in FWS) in the same folder list beside the slots. Loading one is a
//! clean install, as a clean-flash image would be: its flash.bin from 0x4000 and its resource and extra regions at
//! their addresses, and every other sector of the firmware's part erased. Resources that name no address, or one
//! they can't go to, are left out ([`Slot::left_out`]): only the firmware's own installer knows where they go. What
//! was on the unit is saved as a slot first, as for any load, so the clean install loses nothing.
//!
//! Each unit keeps which slot it holds, and a load it hasn't finished, in <8 hex digits of its unique ID>.DAT there.
//!
//! The flash is the caller's ([`Nor`]: m-bootloader's chip on the unit, an image in tests/slots_host.rs), and so are
//! the progress shown and the check that firmware would start ([`Hooks`]).
use core::cell::RefCell;
use kit::app::feed;
use kit::fat::{self, ATTR_ARCHIVE, Bound, Entry, Error, Named, Volume};
use kit::mboot::formats::{Flash, Nor, crc16, crc32, enc, le16, le32, put_le16, put_le32};
use kit::Aligned;

pub const SLOT_FLASH_SIZE: u32 = 0x10_0000;
pub const SLOT_NAME_MOST: usize = 40;
pub const MOST_SLOTS: usize = 40;
/// The firmware files listed at once: a window on them all, after the slots in the list, which moves as the list is
/// scrolled ([`Slots::show_files`]), so a card can hold any number.
pub const FILES_PAGE: usize = 40;
const SECTOR: u32 = 0x1000;
const CARD_SECTOR: usize = 512;
const HEADER: usize = 512;
const FIRST: u32 = 0x4000;
const END: u32 = 0xf_f000;
const FORMAT: u8 = 1;
const STATE_MAGIC: &[u8; 4] = b"MSLT";
const READ_ERROR: Error = "CARD READ ERROR";
const WRITE_ERROR: Error = "CARD WRITE ERROR";
const FLASH_ERROR: Error = "FLASH ERROR";
const DAMAGED: Error = "SLOT IS DAMAGED";
const MISSING: Error = "MISSING";
const PROGRESS_EVERY: u32 = 8;
pub const IDENTITY_MOST: usize = 31;
/// flash.bin, the resource region and up to four extra regions (fm1-base's loader writes four).
pub const MOST_REGIONS: usize = 6;
const PACKAGE_DAMAGED: Error = "FIRMWARE FILE IS DAMAGED";
// A package (m-bootloader SPEC §5.6, "Firmware packages"): the identity woven into its first blocks of 48 bytes, one
// byte a block, then a 64-byte header and a list of 80-byte entries, each decoded with ENC FFFF on its own.
const PACKAGE_BLOCK: usize = 48;
const PACKAGE_KEEP: usize = 47;
const PACKAGE_MIN_PREFIX: usize = 20;
/// What the woven blocks hold once the identity has ended.
const PACKAGE_SENTINEL: u8 = 0x7d;
const PACKAGE_HEAD: usize = 64;
const PACKAGE_ENTRY: usize = 80;
const PACKAGE_MOST_ENTRIES: usize = 16;
/// What's read of a package to find its list: the woven blocks, the header and the list fit.
const PACKAGE_READ: usize = 4096;
const TYPE_FLASH: u16 = 0;
const TYPE_RESOURCES: u16 = 101;
const TYPE_EXTRA: u16 = 102;
/// A region's flash address in its entry (fm1-base's tools/fm1pkg_make.py, felucca-bsp's loader). Zero is none given.
const REGION_AT: usize = 0x14;

/// What the app gives: where progress shows, and the bootloader's check.
pub trait Hooks {
    /// What's being done, in words, and how far it's got.
    fn progress(&mut self, _what: &'static str, _done: u32, _total: u32) {}
    /// Whether an image holds firmware that would start: `image` reads it like flash. (One type for both images, so
    /// the check is built once, as C's took a function to read with.)
    fn valid(&mut self, image: &dyn Flash) -> bool;
}

/// A part of a firmware package that goes onto the flash: `flash.bin`, or a region the package's loader would write
/// after it (the resource region, type 101, and extra regions, type 102).
#[derive(Clone, Copy)]
pub struct Region {
    /// Where it goes on the flash.
    pub at: u32,
    pub size: u32,
    /// Where it starts in the package's image (the file without its woven identity bytes).
    pub offset: u32,
    pub crc: u16,
}

impl Region {
    const EMPTY: Region = Region { at: 0, size: 0, offset: 0, crc: 0 };
}

/// A slot in the list.
#[derive(Clone, Copy)]
pub struct Slot {
    /// The short name, padded with spaces.
    pub id: [u8; 8],
    /// What to show: the long name without .slt or .fwsc, in UTF-8, ending in a zero.
    pub name: [u8; SLOT_NAME_MOST + 1],
    pub file: Entry,
    /// Its header is whole.
    pub sound: bool,
    pub stored: [u8; 32],
    /// The sectors a load writes.
    pub sectors: u32,
    /// A firmware package (.fwsc) rather than a slot: it holds firmware only, and a load is a clean install.
    pub package: bool,
    /// A package's identity, as M-UPGRADE reads it (FM-1_015, SMK-37 Pro_016), ending in a zero.
    pub identity: [u8; IDENTITY_MOST + 1],
    pub regions: [Region; MOST_REGIONS],
    pub region_count: usize,
    /// A package has resources that an install doesn't write, as they don't say where they go, or can't go there.
    pub left_out: bool,
    /// A package's woven blocks.
    pub prefix: u32,
}

impl Slot {
    pub const EMPTY: Slot = Slot {
        id: [0; 8],
        name: [0; SLOT_NAME_MOST + 1],
        file: Entry { name: [0; 8], start: 0, size: 0 },
        sound: false,
        stored: [0; 32],
        sectors: 0,
        package: false,
        identity: [0; IDENTITY_MOST + 1],
        regions: [Region::EMPTY; MOST_REGIONS],
        region_count: 0,
        left_out: false,
        prefix: 0,
    };

    /// The name, without its zero.
    pub fn name(&self) -> &[u8] {
        fat::until_zero(&self.name)
    }
}

/// The card's volume, and the board, which says what a load writes: what reads a slot as if it were flash.
struct Store {
    volume: Volume,
    /// 1 FM-1, 2 SMK-37.
    board: u32,
}

/// The buffers, which the DMA and the card fill.
struct Buffers {
    flash_data: Aligned<{ SECTOR as usize }>,
    file_data: Aligned<{ SECTOR as usize }>,
    header: Aligned<HEADER>,
    state_block: Aligned<CARD_SECTOR>,
    named: [Named; MOST_SLOTS],
    /// The firmware files in the window, in the card's order, which is the list's: where the window moves from.
    files: [Named; FILES_PAGE],
}

/// Where the firmware files' window is: what it was listed from, kept so it's listed the same way again.
#[derive(Clone, Copy)]
enum Anchor {
    First,
    Last,
    From(Named),
    UpTo(Named),
}

pub struct Slots {
    store: Store,
    work: Buffers,
    pub folder: u32,
    pub has_folder: bool,
    /// The slots, then the firmware files in the window.
    pub list: [Slot; MOST_SLOTS + FILES_PAGE],
    pub count: usize,
    /// There are more slots than the list has room for.
    pub more: bool,
    /// The firmware files on the card, and where the window's first is among them.
    pub files_total: usize,
    pub files_first: usize,
    anchor: Anchor,
    /// Ids, with no slot as all zeros.
    pub active: [u8; 8],
    pub pending: [u8; 8],
    has_state: bool,
    state_file: Entry,
    unit_name: [u8; 11],
    jedec: u32,
}

/// What a load writes: the firmware's part of the flash, without the SMK-37's Bluetooth and calibration sectors.
fn in_scope(board: u32, address: u32) -> bool {
    if !(FIRST..END).contains(&address) {
        return false;
    }
    board != 2 || !(0xc_0000..0xc_2000).contains(&address)
}

/// The firmware's part of the flash, a sector at a time, with what a load doesn't write left out.
fn firmware_sectors(board: u32) -> impl Iterator<Item = u32> {
    (FIRST..END).step_by(SECTOR as usize).filter(move |&at| in_scope(board, at))
}

fn blank(data: &[u8]) -> bool {
    data.iter().all(|&b| b == 0xff)
}

/// A package's region that has this byte of the flash.
fn region_at(slot: &Slot, address: u32) -> Option<&Region> {
    slot.regions[..slot.region_count].iter().find(|r| (r.at..r.at + r.size).contains(&address))
}

/// Where a byte of a package's image is in its file: the woven blocks have one byte more in each.
fn package_offset(prefix: u32, image: u32) -> u32 {
    let woven = prefix * PACKAGE_KEEP as u32;
    if image < woven {
        image / PACKAGE_KEEP as u32 * PACKAGE_BLOCK as u32 + image % PACKAGE_KEEP as u32
    } else {
        image + prefix
    }
}

/// Reads a package's identity, header and list from the start of its file, `raw`, into `slot`. The regions' CRCs
/// are checked before a load (check_data), not here.
fn parse_package(raw: &[u8; PACKAGE_READ], file_size: u32, board: u32, slot: &mut Slot) -> bool {
    // Of the woven bytes only the first is inside the header, so it can be read before knowing how many there are.
    let mut head = [0u8; PACKAGE_HEAD];
    head[..PACKAGE_KEEP].copy_from_slice(&raw[..PACKAGE_KEEP]);
    head[PACKAGE_KEEP..].copy_from_slice(&raw[PACKAGE_BLOCK..PACKAGE_HEAD + 1]);
    enc(0xffff, &mut head);
    let count = usize::from(le16(&head, 8));
    let total = le32(&head, 4);
    if crc16(0, &head[2..]) != le16(&head, 0) || count == 0 || count > PACKAGE_MOST_ENTRIES {
        return false;
    }
    // The image's size is without them, so they're the rest of the file. They can't be counted by their values: the
    // identity can go on past the twentieth, and the image's own bytes can be the same as the sentinel.
    let prefix = match file_size.checked_sub(total) {
        Some(n) if n >= PACKAGE_MIN_PREFIX as u32 && n <= file_size / PACKAGE_BLOCK as u32 => n as usize,
        _ => return false,
    };
    // Once the identity has ended, the rest are all the sentinel, as far as read. (A file with more after its image
    // would count more blocks, whose bytes are the image's, so it shows as damaged now rather than at a load.)
    let (mut n, mut ended) = (0, false);
    for i in 0..prefix.min(PACKAGE_READ / PACKAGE_BLOCK) {
        let marker = raw[i * PACKAGE_BLOCK + PACKAGE_KEEP];
        if marker == PACKAGE_SENTINEL {
            ended = true;
        } else if ended {
            return false;
        } else if n < IDENTITY_MOST {
            slot.identity[n] = marker.wrapping_sub((i + 1) as u8);
            n += 1;
        }
    }
    slot.identity[n] = 0;
    let identity = &slot.identity[..n];
    let model: &[u8] = if board == 2 { b"SMK-37" } else { b"FM-1_" };
    if !identity.starts_with(model) {
        return false;
    }
    let image = |i: usize| raw.get(package_offset(prefix as u32, i as u32) as usize).copied();
    let mut list_crc = 0;
    let mut flash_bin = None;
    let mut resources = [Region::EMPTY; PACKAGE_MOST_ENTRIES];
    let mut resource_count = 0;
    slot.left_out = false;
    for e in 0..count {
        let mut entry = [0u8; PACKAGE_ENTRY];
        for (i, b) in entry.iter_mut().enumerate() {
            let Some(v) = image(PACKAGE_HEAD + e * PACKAGE_ENTRY + i) else { return false };
            *b = v;
        }
        // The list's CRC is of the bytes as stored.
        list_crc = crc16(list_crc, &entry);
        enc(0xffff, &mut entry);
        let kind = le16(&entry, 0);
        let (offset, size) = (le32(&entry, 8), le32(&entry, 12));
        let at = match kind {
            TYPE_FLASH if &entry[64..74] == b"flash.bin\0" => 0,
            TYPE_RESOURCES | TYPE_EXTRA => le32(&entry, REGION_AT),
            _ => continue,
        };
        if size == 0 {
            continue;
        }
        // A region stays inside the image. (An SMK-37 Pro package's 36 woven blocks reach into flash.bin.)
        if offset.checked_add(size).is_none_or(|end| end > total) {
            return false;
        }
        let region = Region { at, size, offset, crc: le16(&entry, 4) };
        if kind == TYPE_FLASH {
            flash_bin = flash_bin.or(Some(region));
        } else if at != 0 {
            resources[resource_count] = region;
            resource_count += 1;
        } else if kind == TYPE_RESOURCES {
            // (An extra with no address isn't for the flash: Shrub's crcs.bin, four bytes for each sector it installs.)
            slot.left_out = true;
        }
    }
    if list_crc != le16(&head, 2) {
        return false;
    }
    // flash.bin has to reach the firmware's first sector, and go only where a load writes: not cut short, or with the
    // SMK-37's kept sectors missing from it.
    let Some(flash_bin) =
        flash_bin.filter(|r| r.size > FIRST && (FIRST..r.size).step_by(SECTOR as usize).all(|a| in_scope(board, a)))
    else {
        return false;
    };
    slot.regions[0] = flash_bin;
    slot.region_count = 1;
    // The others go only where a load writes, on sectors of their own.
    for r in &resources[..resource_count] {
        let fits = slot.region_count < MOST_REGIONS
            && r.at % SECTOR == 0
            && r.at.checked_add(r.size).is_some_and(|end| {
                end <= SLOT_FLASH_SIZE
                    && (r.at..end).step_by(SECTOR as usize).all(|a| in_scope(board, a))
                    && slot.regions[..slot.region_count].iter().all(|o| end <= o.at || o.at + o.size <= r.at)
            });
        if fits {
            slot.regions[slot.region_count] = *r;
            slot.region_count += 1;
        } else {
            slot.left_out = true;
        }
    }
    slot.package = true;
    slot.prefix = prefix as u32;
    slot.sectors = firmware_sectors(board).count() as u32;
    true
}

/// Structural package/model validation for the custom importer. Region CRCs and
/// firmware bootability remain checked again by the installer before any flash write.
pub fn inspect_package(volume:&mut Volume,file:&Entry,board:u32)->Option<Slot> {
    let mut raw=[0u8;PACKAGE_READ];let mut slot=Slot::EMPTY;
    if file.size < PACKAGE_READ as u32 || !volume.read(file,0,&mut raw) || !parse_package(&raw,file.size,board,&mut slot){return None;}
    Some(slot)
}

fn is_stored(stored: &[u8; 32], address: u32) -> bool {
    let n = (address / SECTOR) as usize;
    stored[n / 8] >> (n % 8) & 1 != 0
}

/// Where a stored sector is in its slot's file.
fn file_offset(stored: &[u8; 32], address: u32) -> u32 {
    let before = (0..address / SECTOR).filter(|&i| is_stored(stored, i * SECTOR)).count() as u32;
    HEADER as u32 + before * SECTOR
}

fn lower(c: u8) -> u8 {
    c | if c.is_ascii_uppercase() { 32 } else { 0 }
}

/// Equal, ignoring ASCII case.
fn lower_equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| lower(x) == lower(y))
}

/// In order, ignoring ASCII case, with a name before any longer one it starts.
fn name_before(a: &[u8], b: &[u8]) -> bool {
    let (mut a, mut b) = (a.iter().chain(&[0]), b.iter().chain(&[0]));
    loop {
        let (x, y) = (lower(*a.next().unwrap_or(&0)), lower(*b.next().unwrap_or(&0)));
        if x != y || x == 0 {
            return x < y;
        }
    }
}

/// The name to show: the long name without its extension.
fn show_name(out: &mut [u8; SLOT_NAME_MOST + 1], from: &[u8]) {
    let mut n = from.len().min(SLOT_NAME_MOST + 5);
    if n >= 4 && from[n - 4] == b'.' && lower_equal(&from[n - 3..], b"slt") {
        n -= 4;
    } else if n >= 5 && from[n - 5] == b'.' && lower_equal(&from[n - 4..], b"fwsc") {
        n -= 5;
    }
    let n = n.min(SLOT_NAME_MOST);
    out[..n].copy_from_slice(&from[..n]);
    out[n] = 0;
}

fn with_extension(name: &[u8; 8], extension: &[u8; 3]) -> [u8; 11] {
    let mut out = [b' '; 11];
    out[..8].copy_from_slice(name);
    out[8..].copy_from_slice(extension);
    out
}

/// A name and ".slt" after it: the slot's long name. Returns its length.
fn long_name(name: &[u8], out: &mut [u8; SLOT_NAME_MOST + 4]) -> usize {
    out[..name.len()].copy_from_slice(name);
    out[name.len()..name.len() + 4].copy_from_slice(b".slt");
    name.len() + 4
}

impl Store {
    /// Bytes of a package's image: in its woven blocks, 47 of each 48 in the file.
    fn read_image(&mut self, slot: &Slot, mut offset: u32, mut to: &mut [u8]) -> bool {
        let woven = slot.prefix * PACKAGE_KEEP as u32;
        while !to.is_empty() {
            let n = if offset < woven { (PACKAGE_KEEP as u32 - offset % PACKAGE_KEEP as u32).min(woven - offset) } else { u32::MAX };
            let n = (n as usize).min(to.len());
            let (part, rest) = to.split_at_mut(n);
            if !self.volume.read(&slot.file, package_offset(slot.prefix, offset), part) {
                return false;
            }
            offset += n as u32;
            to = rest;
        }
        true
    }

    /// A firmware package's identity and list, so the slot is sound if it's for this model and whole as far as read.
    fn read_package(&mut self, raw: &mut [u8; PACKAGE_READ], slot: &mut Slot) -> bool {
        slot.sound = false;
        if (slot.file.size as usize) < PACKAGE_READ || !self.volume.read(&slot.file, 0, raw) {
            return false;
        }
        slot.sound = parse_package(raw, slot.file.size, self.board, slot);
        slot.sound
    }

    fn read_header(&mut self, header: &mut [u8; HEADER], slot: &mut Slot) -> bool {
        slot.sound = false;
        if (slot.file.size as usize) < HEADER || !self.volume.read(&slot.file, 0, header) {
            return false;
        }
        if &header[..4] != b"SLOT"
            || header[4] != FORMAT
            || u32::from(header[5]) != self.board
            || usize::from(le16(header, 6)) != HEADER
            || le32(header, 508) != crc32(u32::MAX, &header[..508]) ^ u32::MAX
        {
            return false;
        }
        slot.stored.copy_from_slice(&header[16..48]);
        slot.sectors = le32(header, 8);
        let mut count = 0;
        for at in (0..SLOT_FLASH_SIZE).step_by(SECTOR as usize) {
            if is_stored(&slot.stored, at) {
                if !in_scope(self.board, at) {
                    return false;
                }
                count += 1;
            }
        }
        if count != slot.sectors || slot.file.size != HEADER as u32 + count * SECTOR || !is_stored(&slot.stored, FIRST) {
            return false;
        }
        slot.sound = true;
        true
    }

    /// The flash as it would be after loading the slot: its sectors, blank where it has none, and the unit's own flash
    /// where a load doesn't write. The firmware check reads the boot area's header to find the firmware, so it needs
    /// that.
    fn slot_read(&mut self, flash: &impl Flash, slot: &Slot, mut address: u32, mut to: &mut [u8]) -> bool {
        feed();
        while !to.is_empty() {
            let inside = SECTOR - address % SECTOR;
            let n = (to.len() as u32).min(inside);
            if address >= SLOT_FLASH_SIZE {
                return false;
            }
            let (part, rest) = to.split_at_mut(n as usize);
            if slot.package {
                if !in_scope(self.board, address) {
                    if !flash.read(address, part) {
                        return false;
                    }
                } else {
                    // Byte by byte through the regions, which needn't fill the sector.
                    let mut i = 0;
                    while i < part.len() {
                        let a = address + i as u32;
                        match region_at(slot, a) {
                            Some(r) => {
                                let m = ((r.at + r.size - a) as usize).min(part.len() - i);
                                if !self.read_image(slot, r.offset + (a - r.at), &mut part[i..i + m]) {
                                    return false;
                                }
                                i += m;
                            }
                            None => {
                                part[i] = 0xff;
                                i += 1;
                            }
                        }
                    }
                }
            } else if is_stored(&slot.stored, address) {
                if !self.volume.read(&slot.file, file_offset(&slot.stored, address) + address % SECTOR, part) {
                    return false;
                }
            } else if !in_scope(self.board, address) {
                if !flash.read(address, part) {
                    return false;
                }
            } else {
                part.fill(0xff);
            }
            to = rest;
            address += n;
        }
        true
    }

    /// A sector of the firmware's part as the slot holds it.
    fn slot_sector(&mut self, flash: &impl Flash, slot: &Slot, address: u32, out: &mut [u8; SECTOR as usize]) -> bool {
        self.slot_read(flash, slot, address, out)
    }
}

/// A slot, read as if it were the flash after loading it, for the firmware check.
struct SlotImage<'a, F> {
    store: RefCell<&'a mut Store>,
    flash: &'a F,
    slot: &'a Slot,
}

impl<F: Flash> Flash for SlotImage<'_, F> {
    fn capacity(&self) -> u32 {
        SLOT_FLASH_SIZE
    }

    fn read_inside(&self, address: u32, dst: &mut [u8]) -> bool {
        self.store.borrow_mut().slot_read(self.flash, self.slot, address, dst)
    }
}

/// The unit's flash, for the firmware check, feeding the guard as it goes.
struct OnFlash<'a, F>(&'a F);

impl<F: Flash> Flash for OnFlash<'_, F> {
    fn capacity(&self) -> u32 {
        SLOT_FLASH_SIZE
    }

    fn read_inside(&self, address: u32, dst: &mut [u8]) -> bool {
        feed();
        self.0.read(address, dst)
    }
}

fn hex_name(value: u32) -> [u8; 11] {
    let mut out = [b' '; 11];
    for (i, o) in out[..8].iter_mut().enumerate() {
        *o = b"0123456789ABCDEF"[(value >> (28 - 4 * i) & 15) as usize];
    }
    out
}

/// Whether a name can be a slot's: what a computer allows in a file name, at most SLOT_NAME_MOST characters.
pub fn name_ok(name: &[u8]) -> bool {
    let n = name.len();
    if n == 0 || n > SLOT_NAME_MOST {
        return false;
    }
    let mut full = [0u8; SLOT_NAME_MOST + 4];
    let length = long_name(name, &mut full);
    fat::long_name_ok(&full[..length]) && name[0] != b' ' && name[n - 1] != b' ' && name[n - 1] != b'.'
}

impl Slots {
    /// Nothing read yet: all zeros, so a static of it takes no room in the app's file.
    pub const fn new() -> Slots {
        Slots {
            store: Store { volume: Volume::new(), board: 0 },
            work: Buffers {
                flash_data: Aligned([0; SECTOR as usize]),
                file_data: Aligned([0; SECTOR as usize]),
                header: Aligned([0; HEADER]),
                state_block: Aligned([0; CARD_SECTOR]),
                named: [Named::empty(); MOST_SLOTS],
                files: [Named::empty(); FILES_PAGE],
            },
            folder: 0,
            has_folder: false,
            list: [Slot::EMPTY; MOST_SLOTS + FILES_PAGE],
            count: 0,
            more: false,
            files_total: 0,
            files_first: 0,
            anchor: Anchor::First,
            active: [0; 8],
            pending: [0; 8],
            has_state: false,
            state_file: Entry { name: [0; 8], start: 0, size: 0 },
            unit_name: [0; 11],
            jedec: 0,
        }
    }

    fn volume(&mut self) -> &mut Volume {
        &mut self.store.volume
    }

    // ---- the list ----

    fn slot_with(&self, id: &[u8; 8]) -> Option<usize> {
        if id[0] == 0 {
            return None;
        }
        self.list[..self.count].iter().position(|s| &s.id == id)
    }

    /// The slot an interrupted load was writing.
    pub fn pending(&self) -> Option<usize> {
        self.slot_with(&self.pending)
    }

    fn refresh(&mut self) -> Result<(), Error> {
        self.count = 0;
        self.more = false;
        self.files_total = 0;
        self.files_first = 0;
        if !self.has_folder {
            return Ok(());
        }
        let folder = self.folder;
        let (n, more) = self.store.volume.list_named(folder, b"SLT", &mut self.work.named)?;
        for i in 0..n {
            let named = self.work.named[i];
            self.add(&named, false);
        }
        self.more = more;
        // Slots in the order of the names shown, ignoring ASCII case, rather than the files' with .slt after them.
        let before = |a: &Slot, b: &Slot| name_before(a.name(), b.name());
        for i in 1..self.count {
            let mut j = i;
            while j > 0 && before(&self.list[j], &self.list[j - 1]) {
                self.list.swap(j, j - 1);
                j -= 1;
            }
        }
        // Then the window on the firmware files (NAME.fwsc, whose short names end in FWS), in the card's order, so
        // the window's ends say where it moves from.
        let bound = match &self.anchor {
            Anchor::First => Bound::First,
            Anchor::Last => Bound::Last,
            Anchor::From(n) => Bound::From(n),
            Anchor::UpTo(n) => Bound::UpTo(n),
        };
        let page = self.store.volume.list_named_page(folder, b"FWS", bound, &mut self.work.files)?;
        self.files_total = page.total;
        self.files_first = page.before;
        for i in 0..page.count {
            let named = self.work.files[i];
            self.add(&named, true);
        }
        Ok(())
    }

    /// A slot or firmware file at the end of the list, with what its header says.
    fn add(&mut self, named: &Named, package: bool) {
        let slot = &mut self.list[self.count];
        self.count += 1;
        *slot = Slot::EMPTY;
        slot.file = named.file;
        slot.id = named.file.name;
        show_name(&mut slot.name, named.name());
        feed();
        if package {
            slot.package = true;
            self.store.read_package(&mut self.work.file_data.0, slot);
        } else {
            self.store.read_header(&mut self.work.header.0, slot);
        }
    }

    /// The firmware files in the window: how many, and the first's index in the list.
    fn window(&self) -> (usize, usize) {
        let slots = self.slot_count();
        (self.count - slots, slots)
    }

    /// Whether the window holds the firmware files from `first` to `last`, places among them all (past the end is
    /// left out).
    pub fn holds_files(&self, first: usize, last: usize) -> bool {
        let last = last.min(self.files_total.saturating_sub(1));
        let (n, _) = self.window();
        first > last || (first >= self.files_first && last < self.files_first + n)
    }

    /// A slot's or firmware file's index in the list, by its id.
    pub fn index_of(&self, id: &[u8; 8]) -> Option<usize> {
        self.slot_with(id)
    }

    /// Moves the window on the firmware files so it holds those from `first` to `last` (places among them all, as
    /// many as fit), unless it does already.
    pub fn show_files(&mut self, first: usize, last: usize) -> Result<(), Error> {
        if self.holds_files(first, last) {
            return Ok(());
        }
        let last = last.min(self.files_total.saturating_sub(1));
        let (n, _) = self.window();
        let (from, to) = (self.files_first, self.files_first + n);
        self.anchor = if first == 0 {
            Anchor::First
        } else if last + 1 == self.files_total {
            Anchor::Last
        } else if (from..to).contains(&first) {
            Anchor::From(self.work.files[first - from])
        } else if (from..to).contains(&last) {
            Anchor::UpTo(self.work.files[last - from])
        } else {
            // Far from the window (it doesn't happen a step at a time): from the start, a window at a time.
            self.anchor = Anchor::First;
            self.refresh()?;
            while self.files_first + self.window().0 <= first && self.window().0 > 1 {
                let (n, _) = self.window();
                self.anchor = Anchor::From(self.work.files[n - 1]);
                self.refresh()?;
            }
            return self.show_files(first, last);
        };
        self.refresh()
    }

    /// Select a requested package across the paged file list, without matching a
    /// same-alias saved slot. Used by the M-Deck handoff after remounting.
    pub fn find_package(&mut self, id: &[u8;8]) -> Result<Option<usize>,Error> {
        let mut first=0;
        while first<self.files_total {
            self.show_files(first,first)?;
            if let Some(i)=self.list[..self.count].iter().position(|slot|slot.package && &slot.id==id) {return Ok(Some(i));}
            let next=self.files_first+self.count-self.slot_count();
            if next<=first {return Err("FIRMWARE WINDOW DID NOT ADVANCE");}
            first=next;
        }
        Ok(None)
    }

    /// A firmware file found by its id, the window moved to it: its index in the list.
    fn find_file(&mut self, id: &[u8; 8]) -> Result<Option<usize>, Error> {
        if let Some(i) = self.slot_with(id) {
            return Ok(Some(i));
        }
        self.anchor = Anchor::First;
        self.refresh()?;
        loop {
            if let Some(i) = self.slot_with(id) {
                return Ok(Some(i));
            }
            let (n, _) = self.window();
            if n < 2 || self.files_first + n >= self.files_total {
                return Ok(None);
            }
            self.anchor = Anchor::From(self.work.files[n - 1]);
            self.refresh()?;
        }
    }

    // ---- reading a slot as if it were flash ----

    /// The stored sectors' CRC, as the header says.
    fn check_data(&mut self, hooks: &mut impl Hooks, index: usize) -> Result<(), Error> {
        let slot = self.list[index];
        if !slot.sound {
            return Err(if slot.package { PACKAGE_DAMAGED } else { DAMAGED });
        }
        let work = &mut self.work;
        if slot.package {
            let total: u32 = slot.regions[..slot.region_count].iter().map(|r| r.size.div_ceil(SECTOR)).sum();
            let mut done = 0;
            for r in &slot.regions[..slot.region_count] {
                let mut crc = 0;
                for at in (0..r.size).step_by(SECTOR as usize) {
                    if done % PROGRESS_EVERY == 0 {
                        hooks.progress("CHECKING THE FILE", done, total);
                    }
                    done += 1;
                    feed();
                    let part = &mut work.file_data.0[..(r.size - at).min(SECTOR) as usize];
                    if !self.store.read_image(&slot, r.offset + at, part) {
                        return Err(READ_ERROR);
                    }
                    crc = crc16(crc, part);
                }
                if crc != r.crc {
                    return Err(PACKAGE_DAMAGED);
                }
            }
            return Ok(());
        }
        if !self.store.volume.read(&slot.file, 0, &mut work.header.0) {
            return Err(READ_ERROR);
        }
        let mut crc = u32::MAX;
        for i in 0..slot.sectors {
            if i % PROGRESS_EVERY == 0 {
                hooks.progress("CHECKING THE SLOT", i, slot.sectors);
            }
            feed();
            if !self.store.volume.read(&slot.file, HEADER as u32 + i * SECTOR, &mut work.file_data.0) {
                return Err(READ_ERROR);
            }
            crc = crc32(crc, &work.file_data.0);
        }
        if crc ^ u32::MAX == le32(&work.header.0, 112) { Ok(()) } else { Err(DAMAGED) }
    }

    // ---- this unit's state ----

    fn state_name(&self) -> [u8; 11] {
        let mut name = self.unit_name;
        name[8..].copy_from_slice(b"DAT");
        name
    }

    fn read_state(&mut self) -> Result<(), Error> {
        let name = self.state_name();
        let folder = self.folder;
        let Some(file) = self.volume().find(folder, &name)? else { return Ok(()) };
        self.state_file = file;
        if file.size as usize != CARD_SECTOR {
            return Ok(());
        }
        let block = &mut self.work.state_block.0;
        if !self.store.volume.read(&file, 0, block) {
            return Err(READ_ERROR);
        }
        self.has_state = true;
        if &block[..4] == STATE_MAGIC && block[4] == 2 && crc16(0, &block[..26]) == le16(block, 26) {
            self.active.copy_from_slice(&block[8..16]);
            self.pending.copy_from_slice(&block[16..24]);
        }
        Ok(())
    }

    /// One sector of the card, so it's either as it was or as it now is.
    fn write_state(&mut self) -> Result<(), Error> {
        let block = &mut self.work.state_block.0;
        block.fill(0);
        block[..4].copy_from_slice(STATE_MAGIC);
        block[4] = 2;
        block[8..16].copy_from_slice(&self.active);
        block[16..24].copy_from_slice(&self.pending);
        put_le16(block, 26, crc16(0, &block[..26]));
        let volume = &mut self.store.volume;
        if self.has_state {
            return if volume.write(self.state_file.start, 0, block) { Ok(()) } else { Err(WRITE_ERROR) };
        }
        let start = volume.reserve(CARD_SECTOR as u32)?;
        if !volume.write(start, 0, block) {
            return Err(WRITE_ERROR);
        }
        let name = self.state_name();
        let folder = self.folder;
        self.volume().add(folder, &name, ATTR_ARCHIVE, start, CARD_SECTOR as u32)?;
        self.state_file.start = start;
        self.state_file.size = CARD_SECTOR as u32;
        self.has_state = true;
        Ok(())
    }

    /// Mounts, lists the slots, and reads what this unit's last load left. `board` is 1 FM-1 or 2 SMK-37; `jedec` goes
    /// in what's saved.
    pub fn open(&mut self, card_sectors: u32, uid: &[u8; 8], jedec: u32, board: u32) -> Result<(), Error> {
        self.store.board = board;
        self.count = 0;
        self.more = false;
        self.has_folder = false;
        self.has_state = false;
        self.jedec = jedec;
        self.active = [0; 8];
        self.pending = [0; 8];
        self.unit_name = hex_name(crc32(u32::MAX, uid) ^ u32::MAX);
        let volume = self.volume();
        volume.mount(card_sectors)?;
        // Nothing's made until there's something to save.
        let mut c = volume.root();
        let found = volume
            .folder(&mut c, b"MBOOT      ", MISSING)
            .and_then(|()| volume.folder(&mut c, b"SLOTS      ", MISSING))
            .and_then(|()| volume.folder(&mut c, model_folder(board), MISSING));
        match found {
            Err(MISSING) => return Ok(()),
            Err(e) => return Err(e),
            Ok(()) => {}
        }
        self.folder = c;
        self.has_folder = true;
        self.anchor = Anchor::First;
        self.read_state()?;
        self.refresh()?;
        // A stopped install's firmware file, wherever it is among them.
        if self.pending[0] != 0 {
            let pending = self.pending;
            self.find_file(&pending)?;
        }
        Ok(())
    }

    fn make_folders(&mut self) -> Result<(), Error> {
        if self.has_folder {
            return Ok(());
        }
        let board = self.store.board;
        let volume = self.volume();
        let mut c = volume.root();
        volume.make_folder(&mut c, b"MBOOT      ")?;
        volume.make_folder(&mut c, b"SLOTS      ")?;
        volume.make_folder(&mut c, model_folder(board))?;
        self.folder = c;
        self.has_folder = true;
        Ok(())
    }

    // ---- comparing ----

    /// Whether a slot and the flash hold the same thing, as far as a load is concerned.
    fn same_as_flash(&mut self, flash: &impl Flash, index: usize) -> Result<bool, Error> {
        let slot = &self.list[index];
        if !slot.sound {
            return Ok(false);
        }
        let work = &mut self.work;
        let board = self.store.board;
        for at in firmware_sectors(board) {
            if !flash.read(at, &mut work.flash_data.0) {
                return Err(FLASH_ERROR);
            }
            if !slot.package && !is_stored(&slot.stored, at) {
                feed();
                if !blank(&work.flash_data.0) {
                    return Ok(false);
                }
                continue;
            }
            if !self.store.slot_sector(flash, slot, at, &mut work.file_data.0) {
                return Err(READ_ERROR);
            }
            if work.file_data.0 != work.flash_data.0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The slot holding what's on the unit. It leaves out what a load doesn't write.
    pub fn on_unit(&mut self, flash: &impl Flash) -> Option<usize> {
        // The active slot is the likely one, and differing slots stop at their first sector.
        let active = self.slot_with(&self.active);
        if let Some(a) = active
            && self.same_as_flash(flash, a) == Ok(true)
        {
            return active;
        }
        (0..self.count).find(|&i| Some(i) != active && self.same_as_flash(flash, i) == Ok(true))
    }

    // ---- saving ----

    fn name_taken(&self, name: &[u8]) -> bool {
        // Only slots: a firmware file of the same name is NAME.fwsc, another file.
        self.list[..self.count].iter().any(|s| !s.package && lower_equal(s.name(), name))
    }

    /// A name no slot has: base, or base with a number after it, ending in a zero. Returns its length.
    pub fn free_name(&self, base: &[u8], out: &mut [u8; SLOT_NAME_MOST + 1]) -> usize {
        let mut n = base.len().min(SLOT_NAME_MOST);
        out[..n].copy_from_slice(&base[..n]);
        out[n] = 0;
        if !self.name_taken(&out[..n]) {
            return n;
        }
        // Room for " 999", and no space left before it.
        n = n.min(SLOT_NAME_MOST - 4);
        while n > 0 && out[n - 1] == b' ' {
            n -= 1;
        }
        let mut m = n;
        for k in 2..1000u32 {
            m = n;
            out[m] = b' ';
            m += 1;
            if k >= 100 {
                out[m] = b'0' + (k / 100) as u8;
                m += 1;
            }
            if k >= 10 {
                out[m] = b'0' + (k / 10 % 10) as u8;
                m += 1;
            }
            out[m] = b'0' + (k % 10) as u8;
            m += 1;
            out[m] = 0;
            if !self.name_taken(&out[..m]) {
                return m;
            }
        }
        m
    }

    /// What's on the unit, the firmware's part of it, into a new chain: the header, then the sectors that aren't
    /// blank. It's read back before anything names it. On error the chain is gone again. Returns its start and size.
    fn copy_flash(&mut self, flash: &impl Flash, hooks: &mut impl Hooks, name: &[u8]) -> Result<(u32, u32), Error> {
        let board = self.store.board;
        let work = &mut self.work;
        let mut stored = [0u8; 32];
        let mut count = 0;
        for at in firmware_sectors(board) {
            feed();
            if !flash.read(at, &mut work.flash_data.0) {
                return Err(FLASH_ERROR);
            }
            if at == FIRST || !blank(&work.flash_data.0) {
                stored[(at / SECTOR / 8) as usize] |= 1 << (at / SECTOR % 8);
                count += 1;
            }
        }
        let size = HEADER as u32 + count * SECTOR;
        let volume = &mut self.store.volume;
        let start = volume.reserve(size)?;
        let mut error = None;
        let (mut crc, mut done) = (u32::MAX, 0);
        for at in (FIRST..END).step_by(SECTOR as usize) {
            if error.is_some() {
                break;
            }
            if !is_stored(&stored, at) {
                continue;
            }
            if done % PROGRESS_EVERY == 0 {
                hooks.progress("SAVING", done, count);
            }
            feed();
            if !flash.read(at, &mut work.flash_data.0) {
                error = Some(FLASH_ERROR);
            } else if !volume.write(start, HEADER as u32 + done * SECTOR, &work.flash_data.0) {
                error = Some(WRITE_ERROR);
            }
            crc = crc32(crc, &work.flash_data.0);
            done += 1;
        }
        if error.is_none() {
            let header = &mut work.header.0;
            header.fill(0);
            header[..4].copy_from_slice(b"SLOT");
            header[4] = FORMAT;
            header[5] = board as u8;
            put_le16(header, 6, HEADER as u16);
            put_le32(header, 8, count);
            put_le32(header, 12, self.jedec);
            header[16..48].copy_from_slice(&stored);
            for (h, &c) in header[48..48 + 63].iter_mut().zip(name.iter().take_while(|&&c| c != 0)) {
                *h = c;
            }
            put_le32(header, 112, crc ^ u32::MAX);
            put_le32(header, 508, crc32(u32::MAX, &header[..508]) ^ u32::MAX);
            if !volume.write(start, 0, header) {
                error = Some(WRITE_ERROR);
            }
        }
        let mut copy = Slot::EMPTY;
        copy.file.start = start;
        copy.file.size = size;
        copy.stored = stored;
        copy.sectors = count;
        if error.is_none() && !self.store.read_header(&mut work.header.0, &mut copy) {
            error = Some("CARD WROTE WRONGLY");
        }
        done = 0;
        for at in (FIRST..END).step_by(SECTOR as usize) {
            if error.is_some() {
                break;
            }
            if !is_stored(&stored, at) {
                continue;
            }
            if done % PROGRESS_EVERY == 0 {
                hooks.progress("CHECKING", done, count);
            }
            done += 1;
            if !self.store.slot_sector(flash, &copy, at, &mut work.file_data.0) {
                error = Some(READ_ERROR);
            } else if !flash.read(at, &mut work.flash_data.0) {
                error = Some(FLASH_ERROR);
            } else if work.file_data.0 != work.flash_data.0 {
                error = Some("CARD WROTE WRONGLY");
            }
        }
        if let Some(e) = error {
            let volume = &mut self.store.volume;
            let _ = volume.release(start);
            let _ = volume.commit();
            return Err(e);
        }
        Ok((start, size))
    }

    /// SLOT0001 and on, the first no file here has.
    fn free_id(&self) -> [u8; 8] {
        let mut id = *b"SLOT0000";
        for n in 1..10000u32 {
            id[4] = b'0' + (n / 1000) as u8;
            id[5] = b'0' + (n / 100 % 10) as u8;
            id[6] = b'0' + (n / 10 % 10) as u8;
            id[7] = b'0' + (n % 10) as u8;
            if self.slot_with(&id).is_none() {
                break;
            }
        }
        id
    }

    /// Saves what's on the unit as a new slot with this name (made unique if a slot has it already).
    pub fn save_new(&mut self, flash: &impl Flash, hooks: &mut impl Hooks, wanted: &[u8]) -> Result<(), Error> {
        if self.slot_count() >= MOST_SLOTS {
            return Err("TOO MANY SLOTS");
        }
        if !name_ok(wanted) {
            return Err("NAME NOT ALLOWED");
        }
        let mut name = [0u8; SLOT_NAME_MOST + 1];
        let n = self.free_name(wanted, &mut name);
        let mut full = [0u8; SLOT_NAME_MOST + 4];
        let full_length = long_name(&name[..n], &mut full);
        self.make_folders()?;
        let (start, size) = self.copy_flash(flash, hooks, &name[..n])?;
        let id = self.free_id();
        let folder = self.folder;
        let volume = self.volume();
        if let Err(e) = volume.add_named(folder, &with_extension(&id, b"SLT"), &full[..full_length], ATTR_ARCHIVE, start, size) {
            // Nothing names it, so it would only be lost.
            let _ = volume.release(start);
            let _ = volume.commit();
            return Err(e);
        }
        self.active = id;
        self.write_state()?;
        self.volume().commit()?;
        self.refresh()
    }

    /// Settings go over the slot they came from: a new chain, then its entry points at it. Its name stays.
    fn save_over(&mut self, flash: &impl Flash, hooks: &mut impl Hooks, index: usize) -> Result<(), Error> {
        let slot = self.list[index];
        let (start, size) = self.copy_flash(flash, hooks, slot.name())?;
        let folder = self.folder;
        let volume = self.volume();
        volume.swap(folder, &with_extension(&slot.id, b"SLT"), start, size)?;
        volume.commit()?;
        self.refresh()
    }

    /// What's on the unit, saved unless a slot holds it, or it isn't valid: an interrupted load can leave that, and the
    /// slot being loaded then holds the only good copy. Settings go over the slot they came from, but firmware that
    /// isn't that slot's gets its own. So does what's on the unit when that slot is the one being loaded, or there'd
    /// be nothing to go back to.
    fn save_first(&mut self, flash: &impl Flash, hooks: &mut impl Hooks, target: &[u8; 8]) -> Result<(), Error> {
        let held = self.on_unit(flash).is_some();
        // After a stopped load the unit holds part of it, and what was there before was saved when it began.
        let stopped = self.pending[0] != 0;
        if held || stopped || !hooks.valid(&OnFlash(flash)) {
            return Ok(());
        }
        // Named "Saved", or after the firmware file when the unit's firmware came from one whose slot wasn't made.
        let mut base = [0u8; SLOT_NAME_MOST];
        base[..5].copy_from_slice(b"Saved");
        let mut base_n = 5;
        if let Some(active) = self.slot_with(&self.active)
            && &self.active != target
            && self.list[active].sound
        {
            // Its firmware is still there when the firmware's first sector is the same.
            let work = &mut self.work;
            if !self.store.slot_sector(flash, &self.list[active], FIRST, &mut work.file_data.0) {
                return Err(READ_ERROR);
            }
            if !flash.read(FIRST, &mut work.flash_data.0) {
                return Err(FLASH_ERROR);
            }
            if work.file_data.0 == work.flash_data.0 {
                if !self.list[active].package {
                    return self.save_over(flash, hooks, active);
                }
                let name = self.list[active].name();
                base_n = name.len().min(SLOT_NAME_MOST);
                base[..base_n].copy_from_slice(&name[..base_n]);
            }
        }
        let mut name = [0u8; SLOT_NAME_MOST + 1];
        let n = self.free_name(&base[..base_n], &mut name);
        self.save_new(flash, hooks, &name[..n])
    }

    // ---- loading ----

    /// A sector of the slot onto the flash: what differs is erased and written, and a blank sector only erased.
    fn write_sector(&mut self, flash: &impl Nor, slot: &Slot, at: u32, erased: bool) -> Result<(), Error> {
        let work = &mut self.work;
        if !self.store.slot_sector(flash, slot, at, &mut work.file_data.0) {
            return Err(READ_ERROR);
        }
        if !flash.read(at, &mut work.flash_data.0) {
            return Err(FLASH_ERROR);
        }
        if work.file_data.0 == work.flash_data.0 && !erased {
            return Ok(());
        }
        feed();
        if !erased && !flash.erase(at, SECTOR) {
            return Err(FLASH_ERROR);
        }
        if !blank(&work.file_data.0) && !flash.program(at, &work.file_data.0) {
            return Err(FLASH_ERROR);
        }
        if !flash.read(at, &mut work.flash_data.0) || work.file_data.0 != work.flash_data.0 {
            return Err(FLASH_ERROR);
        }
        Ok(())
    }

    /// Installs a firmware package (a clean install, after saving what's on the unit), then makes it a slot named after
    /// the package, which the unit then belongs to: its changes go there from then on.
    pub fn install(&mut self, flash: &impl Nor, hooks: &mut impl Hooks, index: usize) -> Result<(), Error> {
        if index >= self.count || !self.list[index].package {
            return Err(PACKAGE_DAMAGED);
        }
        let id = self.list[index].id;
        self.load(flash, hooks, index)?;
        let index = self.slot_with(&id).ok_or(PACKAGE_DAMAGED)?;
        let mut name = [0u8; SLOT_NAME_MOST + 1];
        let n = self.list[index].name().len();
        name[..n].copy_from_slice(self.list[index].name());
        self.save_new(flash, hooks, &name[..n])
    }

    /// The slots, which come first in the list; the firmware files follow.
    pub fn slot_count(&self) -> usize {
        self.list[..self.count].iter().take_while(|slot| !slot.package).count()
    }

    /// Saves what's on the unit, then writes this slot to it. Only returns with no error once it's all done.
    pub fn load(&mut self, flash: &impl Nor, hooks: &mut impl Hooks, index: usize) -> Result<(), Error> {
        if index >= self.count {
            return Err(DAMAGED);
        }
        // Ids, as saving can move things in the list.
        let target = self.list[index].id;
        let package = self.list[index].package;
        hooks.progress(if package { "CHECKING THE FILE" } else { "CHECKING THE SLOT" }, 0, 1);
        if !self.list[index].sound {
            return Err(if package { PACKAGE_DAMAGED } else { DAMAGED });
        }
        self.check_data(hooks, index)?;
        let image = SlotImage { store: RefCell::new(&mut self.store), flash, slot: &self.list[index] };
        if !hooks.valid(&image) {
            return Err(if package { PACKAGE_DAMAGED } else { DAMAGED });
        }
        self.save_first(flash, hooks, &target)?;
        let moved = self.slot_with(&target).ok_or(DAMAGED)?;
        let slot = self.list[moved];
        self.pending = target;
        self.write_state()?;
        // Only what differs, with nothing erased until something does.
        let mut any = false;
        let board = self.store.board;
        for at in firmware_sectors(board) {
            if any {
                break;
            }
            let work = &mut self.work;
            if !self.store.slot_sector(flash, &slot, at, &mut work.file_data.0) {
                return Err(READ_ERROR);
            }
            if !flash.read(at, &mut work.flash_data.0) {
                return Err(FLASH_ERROR);
            }
            any = work.file_data.0 != work.flash_data.0;
        }
        if any {
            // The first firmware sector is erased first and written last, so what's interrupted can't pass as
            // firmware.
            feed();
            if !flash.erase(FIRST, SECTOR) {
                return Err(FLASH_ERROR);
            }
            for at in firmware_sectors(board).skip(1) {
                if at / SECTOR % PROGRESS_EVERY == 0 {
                    hooks.progress(if slot.package { "INSTALLING" } else { "WRITING" }, at / SECTOR, END / SECTOR);
                }
                self.write_sector(flash, &slot, at, false)?;
            }
            self.write_sector(flash, &slot, FIRST, true)?;
        }
        self.active = target;
        self.pending = [0; 8];
        self.write_state()?;
        self.volume().commit()
    }

    pub fn delete(&mut self, index: usize) -> Result<(), Error> {
        if index >= self.count {
            return Err(DAMAGED);
        }
        let id = self.list[index].id;
        let extension = if self.list[index].package { b"FWS" } else { b"SLT" };
        let folder = self.folder;
        self.volume().remove(folder, &with_extension(&id, extension))?;
        if self.active == id {
            self.active = [0; 8];
        }
        if self.pending == id {
            self.pending = [0; 8];
        }
        if self.has_state {
            self.write_state()?;
        }
        self.volume().commit()?;
        self.refresh()
    }
}

impl Default for Slots {
    fn default() -> Self {
        Self::new()
    }
}

/// The board's folder in /MBOOT/SLOTS.
fn model_folder(board: u32) -> &'static [u8; 11] {
    if board == 2 { b"SMK37      " } else { b"FM1        " }
}
