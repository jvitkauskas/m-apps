// SPDX-License-Identifier: MIT
//! Files by path on a FAT32 volume, for an app that changes them as a computer does: names of up to 255 characters,
//! writing anywhere in a file, growing and cutting one, moving and renaming, and listing a folder a name at a time.
//! [`Volume`] has the simpler ways of an app that saves its own files.
//!
//! Paths are UTF-8 with `/` between names; `""` is the root. Names match whatever their case. One that starts with
//! `./` is in the folder given to [`Files::set_home`], such as the app's own (`kit::app::folder()`).
//!
//! One file stays open between calls, and the place in one listing, so a run of reads, writes or names doesn't look its
//! path up each time. What was written is on the card at once, but a file's new size only at [`Files::flush`], or when
//! another file is opened or anything renamed, made or removed.
//!
//! If power goes at any write, files this wasn't changing are as they were. At worst there are clusters no file uses,
//! pieces of a long name that belong to nothing, or a file being renamed under both names: fsck puts each right. A
//! write inside a file changes it in place.
use super::*;

/// The longest path, in bytes.
pub const PATH_BYTES: usize = 256;
/// The longest name, in UTF-16 units.
const MOST_UNITS: usize = 255;
const IN_SECTOR: usize = SECTOR / ENTRY;
/// The short names tried for a long one: NAMENA~1 to ~4, then NAHASH~1 to ~9.
const ALIASES: usize = 13;
const DELETED: u8 = 0xe5;
const ATTR_READ_ONLY: u8 = 0x01;
/// A short name's parts in lower case, as Windows marks them.
const LOWER_BASE: u8 = 0x08;
const LOWER_EXTENSION: u8 = 0x10;

/// Why something couldn't be done.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fail {
    /// Nothing of that name in its folder.
    NotFound,
    /// A folder on the way isn't there.
    NoPath,
    /// FAT can't have that name, or the path is too long.
    BadName,
    Exists,
    NotEmpty,
    /// A read-only file, or a folder moved into itself.
    Denied,
    Full,
    Card(Error),
}

impl From<Error> for Fail {
    fn from(e: Error) -> Fail {
        if e == CARD_FULL { Fail::Full } else { Fail::Card(e) }
    }
}

type Done<T> = core::result::Result<T, Fail>;

/// What a file or folder is.
#[derive(Clone, Copy, Default, Debug)]
pub struct Info {
    pub size: u32,
    /// The last write, as FAT has it. 0 for none.
    pub date: u16,
    pub time: u16,
    pub folder: bool,
}

impl Info {
    fn of(e: &[u8; ENTRY]) -> Info {
        Info {
            size: le32(e, 28),
            date: le16(e, 24) as u16,
            time: le16(e, 22) as u16,
            folder: e[11] & ATTR_FOLDER != 0,
        }
    }
}

/// Entries one after another in a folder: a long name's pieces and the short entry they're for, or free ones. At most
/// 21, so in at most three sectors.
#[derive(Clone, Copy)]
struct Run {
    sectors: [u32; 3],
    /// The first one's place in its sector.
    first: usize,
    count: usize,
}

impl Run {
    const NONE: Run = Run { sectors: [0; 3], first: 0, count: 0 };

    fn add(&mut self, sector: u32, at: usize) {
        if self.count == 0 {
            self.first = at / ENTRY;
        }
        self.count += 1;
        let last = self.last();
        self.sectors[last] = sector;
    }

    /// Which of its sectors is the last.
    fn last(&self) -> usize {
        (self.first + self.count - 1) / IN_SECTOR
    }

    /// Where the short entry is: the last one.
    fn short(&self) -> (u32, usize) {
        (self.sectors[self.last()], (self.first + self.count - 1) % IN_SECTOR * ENTRY)
    }
}

/// A place in a folder: the next entry to read. `w` has the last one's sector, and the long name on the way.
#[derive(Clone, Copy)]
struct Place {
    cluster: u32,
    slot: u32,
    w: Walk,
    run: Run,
}

impl Place {
    const NONE: Place = Place {
        cluster: 0,
        slot: 0,
        w: Walk { sector: 0, previous: 0, at: 0, long_next: 0, long_sum: 0, long_whole: false },
        run: Run::NONE,
    };

    fn start(cluster: u32) -> Place {
        Place { cluster, ..Place::NONE }
    }

    fn no_name(&mut self) {
        self.w.long_next = 0;
        self.w.long_whole = false;
        self.run = Run::NONE;
    }
}

/// A file or folder found: its short entry, where its entries are, and the folder they're in.
struct Item {
    entry: [u8; ENTRY],
    run: Run,
    folder: u32,
}

impl Item {
    fn is_folder(&self) -> bool {
        self.entry[11] & ATTR_FOLDER != 0
    }
}

/// The file kept open.
struct Open {
    path: [u8; PATH_BYTES],
    length: usize,
    on: bool,
    /// Its entry isn't up to date on the card.
    changed: bool,
    read_only: bool,
    sector: u32,
    at: usize,
    start: u32,
    size: u32,
    /// A cluster of it, and which one that is, to go on from. 0 for none.
    cluster: u32,
    index: u32,
}

/// Files by path on the card's volume.
pub struct Files {
    volume: Volume,
    /// The sector the volume's block holds, as it is on the card. 0 for none.
    held: u32,
    /// Free clusters at the last commit, or NO_COUNT.
    free: u32,
    open: Open,
    list_path: [u8; PATH_BYTES],
    list_length: usize,
    list_on: bool,
    list: Place,
    list_index: u32,
    /// The folder of paths that start with `./`: its first cluster, or 0.
    home: u32,
}

/// For comparing names: upper case for the scripts where a letter's two cases have a simple pattern (Latin, Greek,
/// Cyrillic). The full table is 11 KB.
fn fold(u: u16) -> u16 {
    let even_is_upper = |u: u16| u & !1;
    let odd_is_upper = |u: u16| if u & 1 == 0 { u - 1 } else { u };
    match u {
        0x61..=0x7a | 0xe0..=0xf6 | 0xf8..=0xfe => u - 32,
        0xff => 0x178,
        0x100..=0x12f | 0x132..=0x137 | 0x14a..=0x177 => even_is_upper(u),
        0x139..=0x148 | 0x179..=0x17e => odd_is_upper(u),
        0x3ac => 0x386,
        0x3ad..=0x3af => u - 37,
        0x3b1..=0x3c1 | 0x3c3..=0x3cb => u - 32,
        0x3cc => 0x38c,
        0x3cd | 0x3ce => u - 63,
        0x430..=0x44f => u - 32,
        0x450..=0x45f => u - 80,
        0x460..=0x481 | 0x48a..=0x4bf | 0x4d0..=0x52f | 0x1e00..=0x1e95 | 0x1ea0..=0x1eff => even_is_upper(u),
        _ => u,
    }
}

/// A name to look for, ready to compare with many.
struct Wanted {
    units: [u16; MOST_UNITS],
    count: usize,
}

impl Wanted {
    fn new(name: &str) -> Wanted {
        let mut w = Wanted { units: [0; MOST_UNITS], count: 0 };
        for (to, u) in w.units.iter_mut().zip(name.encode_utf16()) {
            *to = fold(u);
            w.count += 1;
        }
        w
    }

    /// From the end, as names in a folder often begin alike.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn is(&self, units: &[u16]) -> bool {
        units.len() == self.count && units.iter().rev().zip(self.units[..self.count].iter().rev()).all(|(&a, &b)| a == b || fold(a) == b)
    }
}

/// The most characters a short name has as a computer shows it: 11 and a dot.
const SHORT_UNITS: usize = 12;

/// A short name as a computer shows it, in up to SHORT_UNITS characters, and how many. A byte past ASCII is in a code page the name
/// doesn't say, so it's shown as a character of no meaning (U+F780 up), which still finds the file.
fn short_units(e: &[u8; ENTRY], out: &mut [u16]) -> usize {
    let mut at = 0;
    let mut put = |c: u8, lower: bool| {
        out[at] = match c {
            0x80.. => 0xf700 + u16::from(c),
            _ if lower => u16::from(c.to_ascii_lowercase()),
            _ => u16::from(c),
        };
        at += 1;
    };
    for (i, &c) in e[..8].iter().enumerate().take_while(|&(_, &c)| c != b' ') {
        // 0x05 stands for 0xE5, which would mark the entry deleted.
        put(if i == 0 && c == 5 { DELETED } else { c }, e[12] & LOWER_BASE != 0);
    }
    if e[8] != b' ' {
        put(b'.', false);
    }
    for &c in e[8..11].iter().take_while(|&&c| c != b' ') {
        put(c, e[12] & LOWER_EXTENSION != 0);
    }
    at
}

/// A name FAT can have, without the spaces and dots at its end, which Windows leaves out too.
fn clean(name: &str) -> Done<&str> {
    let name = name.trim_end_matches([' ', '.']);
    let bad = |c: u8| c < 0x20 || c == 0x7f || b"\\/:*?\"<>|".contains(&c);
    if name.is_empty() || name.bytes().any(bad) || name.encode_utf16().count() > MOST_UNITS {
        return Err(Fail::BadName);
    }
    Ok(name)
}

/// The short name for a name: the same one if it can be (`exact`, with its case bits), or what to make one from.
struct Short {
    name: [u8; 11],
    case: u8,
    exact: bool,
}

impl Short {
    fn of(name: &str) -> Short {
        let mut s = Short { name: [b' '; 11], case: 0, exact: true };
        let (base, extension) = match name.rfind('.') {
            Some(dot) if dot > 0 => (&name[..dot], &name[dot + 1..]),
            _ => (name, ""),
        };
        s.part(base, 0, 8, LOWER_BASE);
        s.part(extension, 8, 11, LOWER_EXTENSION);
        if s.name[0] == b' ' {
            s.name[0] = b'_';
            s.exact = false;
        }
        s
    }

    fn part(&mut self, text: &str, from: usize, to: usize, lower_bit: u8) {
        let (mut at, mut lower, mut upper) = (from, false, false);
        for c in text.chars() {
            if c == ' ' || c == '.' {
                self.exact = false;
                continue;
            }
            if at == to {
                self.exact = false;
                break;
            }
            self.name[at] = if c.is_ascii() && !"+,;=[]".contains(c) {
                lower |= c.is_ascii_lowercase();
                upper |= c.is_ascii_uppercase();
                c.to_ascii_uppercase() as u8
            } else {
                self.exact = false;
                b'_'
            };
            at += 1;
        }
        self.exact &= !(lower && upper);
        if lower {
            self.case |= lower_bit;
        }
    }

    /// The short names to try, in order, for a name that isn't one.
    fn aliases(&self, name: &str) -> [[u8; 11]; ALIASES] {
        let hash = name.encode_utf16().fold(0x811cu16, |h, u| (h ^ fold(u)).wrapping_mul(0x0193).rotate_left(5));
        let mut all = [self.name; ALIASES];
        for (i, a) in all.iter_mut().enumerate() {
            let end = a[..6].iter().position(|&c| c == b' ').unwrap_or(6);
            let (stem, n) = if i < 4 { (end, i + 1) } else { (end.min(2), i - 3) };
            let mut at = stem;
            if i >= 4 {
                for k in 0..4 {
                    a[at] = b"0123456789ABCDEF"[usize::from(hash >> (12 - 4 * k)) & 15];
                    at += 1;
                }
            }
            a[at] = b'~';
            a[at + 1] = b'0' + n as u8;
            a[at + 2..8].fill(b' ');
        }
        all
    }
}

impl Files {
    /// Not mounted yet: all zeros, so a static of it takes no room in the app's file.
    pub const fn new() -> Files {
        Files {
            volume: Volume::new(),
            held: 0,
            free: 0,
            open: Open {
                path: [0; PATH_BYTES],
                length: 0,
                on: false,
                changed: false,
                read_only: false,
                sector: 0,
                at: 0,
                start: 0,
                size: 0,
                cluster: 0,
                index: 0,
            },
            list_path: [0; PATH_BYTES],
            list_length: 0,
            list_on: false,
            list: Place::NONE,
            list_index: 0,
            home: 0,
        }
    }

    /// The folder of paths that start with `./`, by its first cluster. 0: none, and they aren't found.
    pub fn set_home(&mut self, cluster: u32) {
        self.open.on = false;
        self.list_on = false;
        self.home = cluster;
    }

    /// A folder's first cluster, as the launcher gives it to an app: for the tests.
    #[cfg(not(target_arch = "pi32v2"))]
    pub fn cluster(&mut self, path: &str) -> Done<u32> {
        Ok(entry_start(&self.item(path)?.entry))
    }

    /// Mounts the volume on a card of this many sectors, from card::start_card().
    pub fn mount(&mut self, sectors: u32) -> Result<()> {
        self.held = 0;
        self.open.on = false;
        self.list_on = false;
        self.volume.mount(sectors)?;
        self.free = NO_COUNT;
        if self.volume.info_sector != 0 {
            self.load(self.volume.info_sector)?;
            let b = &self.volume.block.0;
            let count = le32(b, 488);
            if le32(b, 0) == FSINFO_SIGNATURE && le32(b, 484) == FSINFO_SIGNATURE2 && count <= self.volume.clusters {
                self.free = count;
            }
        }
        Ok(())
    }

    // ---- sectors ----

    fn load(&mut self, sector: u32) -> Result<()> {
        if self.held != sector {
            self.held = 0;
            if !card::read(sector, &mut self.volume.block.0) {
                return Err(READ_ERROR);
            }
            self.held = sector;
        }
        Ok(())
    }

    /// The block, which is `sector` from now.
    fn store(&mut self, sector: u32) -> Result<()> {
        self.held = 0;
        self.volume.write_block(sector)?;
        self.held = sector;
        Ok(())
    }

    fn flush_fat(&mut self) -> Result<()> {
        if self.volume.flush_fat() { Ok(()) } else { Err(WRITE_ERROR) }
    }

    /// The FAT and the count of free clusters, on the card.
    fn commit(&mut self) -> Result<()> {
        if self.volume.freed == 0 {
            return self.flush_fat();
        }
        self.held = 0;
        let freed = self.volume.freed;
        self.volume.commit()?;
        self.volume.freed = 0;
        if self.free != NO_COUNT {
            self.free = self.free.wrapping_add(freed as u32).min(self.volume.clusters);
        }
        Ok(())
    }

    // ---- folders ----

    /// The entry at a place, whatever it is, and on to the next. None past the folder's last cluster, with the place
    /// as it was.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn raw(&mut self, p: &mut Place) -> Result<Option<[u8; ENTRY]>> {
        let in_cluster = p.slot % (self.volume.per_cluster * IN_SECTOR as u32);
        if p.slot >= MOST_ENTRIES || !self.volume.cluster_ok(p.cluster) {
            return Err(BAD_FOLDER);
        }
        if in_cluster == 0 && p.slot != 0 {
            crate::app::feed();
            let following = self.volume.next(p.cluster);
            if following == 0 {
                return Err(READ_ERROR);
            }
            if Volume::is_end(following) {
                return Ok(None);
            }
            if !self.volume.cluster_ok(following) {
                return Err(BAD_FOLDER);
            }
            p.cluster = following;
        }
        p.w.sector = self.volume.cluster_sector(p.cluster) + in_cluster / IN_SECTOR as u32;
        p.w.at = in_cluster as usize % IN_SECTOR * ENTRY;
        self.load(p.w.sector)?;
        p.slot += 1;
        let mut e = [0u8; ENTRY];
        e.copy_from_slice(&self.volume.block.0[p.w.at..p.w.at + ENTRY]);
        Ok(Some(e))
    }

    /// The next file or folder, without . and .. and the volume's label: its short entry. `p.run` is where its entries
    /// are, and `p.w.long_whole` whether the volume's `long_units` has its long name.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn next(&mut self, p: &mut Place) -> Result<Option<[u8; ENTRY]>> {
        p.no_name();
        while let Some(e) = self.raw(p)? {
            if e[0] == 0 {
                return Ok(None);
            }
            if e[0] != DELETED && e[11] == LONG_ATTRIBUTES {
                if e[0] & LONG_FLAG_LAST != 0 {
                    p.run = Run::NONE;
                }
                self.volume.long_piece(&mut p.w, &e);
                if p.w.long_next == 0 && !p.w.long_whole {
                    p.run = Run::NONE;
                } else {
                    p.run.add(p.w.sector, p.w.at);
                }
                continue;
            }
            if e[0] == DELETED || e[0] == b'.' || e[11] & ATTR_LABEL != 0 {
                p.no_name();
                continue;
            }
            if p.w.long_sum != short_sum(&e) {
                p.w.long_whole = false;
            }
            if !p.w.long_whole {
                p.run = Run::NONE;
            }
            p.run.add(p.w.sector, p.w.at);
            return Ok(Some(e));
        }
        Ok(None)
    }

    /// A name in a folder, which can be its long or its short one.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn find(&mut self, folder: u32, name: &str) -> Result<Option<Item>> {
        let wanted = Wanted::new(name);
        let mut p = Place::start(folder);
        while let Some(entry) = self.next(&mut p)? {
            // Its long name ends with a zero, or with its last piece.
            let long = &self.volume.long_units;
            let mut found = p.w.long_whole
                && matches!(long[wanted.count], 0 | 0xffff)
                && wanted.is(&long[..wanted.count]);
            if !found && wanted.count <= SHORT_UNITS {
                let mut short = [0u16; SHORT_UNITS];
                let n = short_units(&entry, &mut short);
                found = wanted.is(&short[..n]);
            }
            if found {
                return Ok(Some(Item { entry, run: p.run, folder }));
            }
        }
        Ok(None)
    }

    /// The folder a path's last name is in, and that name. Denied if the way there goes through `not_through`.
    fn parent<'p>(&mut self, path: &'p str, not_through: u32) -> Done<(u32, &'p str)> {
        let (mut folder, mut rest) = match path.strip_prefix("./") {
            Some(_) if !self.volume.cluster_ok(self.home) => return Err(Fail::NoPath),
            Some(rest) => (self.home, rest.trim_matches('/')),
            None => (self.volume.root(), path.trim_matches('/')),
        };
        while let Some((name, after)) = rest.split_once('/') {
            if !name.is_empty() {
                let found = self.find(folder, clean(name)?)?.filter(Item::is_folder).ok_or(Fail::NoPath)?;
                folder = entry_start(&found.entry);
                if folder == not_through {
                    return Err(Fail::Denied);
                }
            }
            rest = after;
        }
        Ok((folder, clean(rest)?))
    }

    fn item(&mut self, path: &str) -> Done<Item> {
        let (folder, name) = self.parent(path, 0)?;
        self.find(folder, name)?.ok_or(Fail::NotFound)
    }

    /// Adds a name to a folder, for `entry`: its attributes, times, start and size. `old` is what it's renamed from.
    /// True if the new entries took the old ones' place, so they're gone.
    ///
    /// The entries can be in up to three sectors. The one with the short entry goes last: until then there are only
    /// pieces that belong to nothing. That holds for Linux too, which reads on past a folder's end.
    fn add(&mut self, folder: u32, name: &str, mut entry: [u8; ENTRY], old: Option<&Item>) -> Done<bool> {
        let short = Short::of(name);
        let units = name.encode_utf16().count();
        let pieces = if short.exact { 0 } else { units.div_ceil(LONG_PIECE) };
        let need = pieces + 1;
        // In the old ones' place if they fit and are in one sector, as then one write does it.
        let in_place = old.filter(|o| o.folder == folder && o.run.count >= need && o.run.last() == 0);
        let aliases = short.aliases(name);
        let mut taken = [false; ALIASES];
        let mut run = Run::NONE;
        // Where the folder's end is, if it's in the run: which of the run's sectors, and where in it.
        let mut end = None;
        let mut ended = false;
        let mut p = Place::start(folder);
        loop {
            let enough = in_place.is_some() || run.count == need;
            if ended && enough {
                break;
            }
            let Some(e) = self.raw(&mut p)? else {
                if enough {
                    break;
                }
                self.grow_folder(p.cluster, need - run.count)?;
                continue;
            };
            let here = (p.w.sector, p.w.at);
            let ends = !ended && e[0] == 0;
            ended |= ends;
            if ended || e[0] == DELETED {
                if !enough {
                    run.add(here.0, here.1);
                    if ends {
                        end = Some((run.last(), here.1));
                    }
                }
                continue;
            }
            if !enough {
                run = Run::NONE;
            }
            // (The old one's short name is free only when its place is taken.)
            if e[11] != LONG_ATTRIBUTES && !in_place.is_some_and(|o| o.run.short() == here) {
                for (a, t) in aliases.iter().zip(&mut taken) {
                    *t |= a[..] == e[..11];
                }
            }
        }
        if short.exact {
            entry[..11].copy_from_slice(&short.name);
        } else {
            let free = taken.iter().position(|t| !t).ok_or(Fail::Denied)?;
            entry[..11].copy_from_slice(&aliases[free]);
        }
        entry[12] = if short.exact { short.case } else { 0 };
        let mut spare = 0;
        if let Some(o) = in_place {
            run = o.run;
            spare = o.run.count - need;
            run.first += spare;
            run.count = need;
        }
        for (to, u) in self.volume.long_units.iter_mut().zip(name.encode_utf16()) {
            *to = u;
        }
        let sum = short_sum(&entry);
        let last = run.last();
        // Past the end, whatever is there was never part of the folder: it must be blank before the end goes.
        for i in end.map_or(last, |(i, _)| i) + 1..=last {
            self.load(run.sectors[i])?;
            if self.volume.block.0.iter().any(|&b| b != 0) {
                self.held = 0;
                self.volume.block.0.fill(0);
                self.store(run.sectors[i])?;
            }
        }
        for i in 0..=last {
            let sector = run.sectors[i];
            self.load(sector)?;
            if let Some((_, at)) = end.filter(|&(e, _)| i == e) {
                self.volume.block.0[at..].fill(0);
            }
            // The block isn't what's on the card until it's stored.
            self.held = 0;
            let Volume { block, long_units, .. } = &mut self.volume;
            let b = &mut block.0;
            for k in 0..need {
                if (run.first + k) / IN_SECTOR == i {
                    let at = (run.first + k) % IN_SECTOR * ENTRY;
                    let e = &mut b[at..at + ENTRY];
                    if k == pieces {
                        e.copy_from_slice(&entry);
                    } else {
                        put_piece(e, &long_units[..units], pieces - k, sum);
                    }
                }
            }
            for k in 0..spare {
                b[(run.first - 1 - k) * ENTRY] = DELETED;
            }
            // The old one goes in the same write, if it's here.
            if let Some(o) = old.filter(|o| in_place.is_none() && i == last && o.run.short().0 == sector) {
                b[o.run.short().1] = DELETED;
            }
            self.store(sector)?;
        }
        Ok(in_place.is_some())
    }

    /// Room for this many more entries at a folder's end: blank clusters after its last.
    fn grow_folder(&mut self, last: u32, entries: usize) -> Result<()> {
        let more = self.volume.reserve((entries * ENTRY) as u32)?;
        self.held = 0;
        let mut c = more;
        while self.volume.cluster_ok(c) {
            self.volume.blank_cluster(c)?;
            c = self.volume.next(c);
        }
        if !self.volume.set_next(last, more) {
            return Err(WRITE_ERROR);
        }
        self.flush_fat()
    }

    /// Marks entries deleted, the short one first: pieces without it belong to nothing, which readers skip.
    fn erase(&mut self, run: &Run) -> Result<()> {
        for i in (0..=run.last()).rev() {
            self.load(run.sectors[i])?;
            let from = if i == 0 { run.first } else { 0 };
            let to = (run.first + run.count - i * IN_SECTOR).min(IN_SECTOR);
            for k in from..to {
                self.volume.block.0[k * ENTRY] = DELETED;
            }
            self.store(run.sectors[i])?;
        }
        Ok(())
    }

    // ---- the file kept open ----

    /// The open file's entry up to date on the card.
    fn sync(&mut self) -> Result<()> {
        if !self.open.on || !self.open.changed {
            return Ok(());
        }
        // Its clusters first: an entry never says more than the FAT has.
        self.flush_fat()?;
        self.load(self.open.sector)?;
        let e = &mut self.volume.block.0[self.open.at..self.open.at + ENTRY];
        e[11] |= ATTR_ARCHIVE;
        put16(e, 18, DOS_DATE);
        put16(e, 22, 0);
        put16(e, 24, DOS_DATE);
        put16(e, 20, (self.open.start >> 16) as u16);
        put16(e, 26, self.open.start as u16);
        put32(e, 28, self.open.size);
        self.store(self.open.sector)?;
        self.open.changed = false;
        Ok(())
    }

    /// Before anything that changes a folder: nothing kept open.
    fn forget(&mut self) -> Result<()> {
        self.sync()?;
        self.open.on = false;
        self.list_on = false;
        Ok(())
    }

    fn open(&mut self, path: &str) -> Done<()> {
        if self.open.on && self.open.path[..self.open.length] == *path.as_bytes() {
            return Ok(());
        }
        self.sync()?;
        self.open.on = false;
        let to = self.open.path.get_mut(..path.len()).ok_or(Fail::BadName)?;
        to.copy_from_slice(path.as_bytes());
        self.open.length = path.len();
        let found = self.item(path)?;
        if found.is_folder() {
            return Err(Fail::NotFound);
        }
        let o = &mut self.open;
        (o.sector, o.at) = found.run.short();
        o.start = entry_start(&found.entry);
        o.size = le32(&found.entry, 28);
        o.read_only = found.entry[11] & ATTR_READ_ONLY != 0;
        o.cluster = 0;
        o.changed = false;
        o.on = true;
        Ok(())
    }

    /// The open file's cluster of this index, from the last one asked for if that's before it. If the chain ends
    /// first, its last cluster. Gives the index it got to.
    fn seek(&mut self, index: u32) -> Result<u32> {
        if self.open.cluster == 0 || self.open.index > index {
            self.open.cluster = self.open.start;
            self.open.index = 0;
        }
        if !self.volume.cluster_ok(self.open.cluster) || index >= self.volume.clusters {
            self.open.cluster = 0;
            return Err(READ_ERROR);
        }
        while self.open.index < index {
            if self.open.index & 0xfff == 0 {
                crate::app::feed();
            }
            let following = self.volume.next(self.open.cluster);
            if Volume::is_end(following) {
                break;
            }
            if !self.volume.cluster_ok(following) {
                return Err(READ_ERROR);
            }
            self.open.cluster = following;
            self.open.index += 1;
        }
        Ok(self.open.index)
    }

    /// The sector with this offset of the open file.
    fn sector_at(&mut self, offset: u32) -> Result<u32> {
        let cluster_bytes = self.volume.cluster_bytes();
        let index = offset / cluster_bytes;
        if self.seek(index)? != index {
            return Err(READ_ERROR);
        }
        Ok(self.volume.cluster_sector(self.open.cluster) + offset % cluster_bytes / SECTOR as u32)
    }

    /// Clusters for the open file to be this long. If there isn't room, nothing changes.
    fn room_for(&mut self, size: u32) -> Result<()> {
        if size == 0 {
            return Ok(());
        }
        let cluster_bytes = self.volume.cluster_bytes();
        let last = (size - 1) / cluster_bytes;
        if last >= self.volume.clusters {
            return Err(CARD_FULL);
        }
        let have = if self.open.start == 0 { 0 } else { self.seek(last)? + 1 };
        if have > last {
            return Ok(());
        }
        // The FAT is written by sync(), before the entry that says how long the file is.
        let first = self.volume.reserve_cached((last - have) * cluster_bytes + 1)?;
        self.open.changed = true;
        if have == 0 {
            self.open.start = first;
            self.open.cluster = 0;
        } else if !self.volume.set_next(self.open.cluster, first) {
            return Err(WRITE_ERROR);
        }
        Ok(())
    }

    // ---- what an app calls ----

    pub fn info(&mut self, path: &str) -> Done<Info> {
        if path.trim_matches('/').is_empty() {
            return Ok(Info { folder: true, ..Info::default() });
        }
        self.sync()?;
        Ok(Info::of(&self.item(path)?.entry))
    }

    /// The file or folder at this place in a folder, in the order the card has them: the length of its name, put in
    /// `name`, and what it is. None past the last. A name `name` has no room for has length 0. Asking for the next, or
    /// the same again, goes on from the last.
    pub fn list(&mut self, path: &str, index: u32, name: &mut [u8]) -> Done<Option<(usize, Info)>> {
        self.sync()?;
        if !self.list_on || self.list_index > index || self.list_path[..self.list_length] != *path.as_bytes() {
            self.list_on = false;
            let to = self.list_path.get_mut(..path.len()).ok_or(Fail::BadName)?;
            to.copy_from_slice(path.as_bytes());
            self.list_length = path.len();
            let folder = if path.trim_matches('/').is_empty() {
                self.volume.root()
            } else {
                entry_start(&Some(self.item(path)?).filter(Item::is_folder).ok_or(Fail::NoPath)?.entry)
            };
            self.list = Place::start(folder);
            self.list_index = 0;
            self.list_on = true;
        }
        loop {
            let mut p = self.list;
            let Some(entry) = self.next(&mut p)? else { return Ok(None) };
            if self.list_index == index {
                if !p.w.long_whole {
                    let n = short_units(&entry, &mut self.volume.long_units);
                    self.volume.long_units[n] = 0;
                }
                let n = if long_name_utf8(&self.volume.long_units, name) {
                    until_zero(name).len()
                } else {
                    0
                };
                return Ok(Some((n, Info::of(&entry))));
            }
            self.list = p;
            self.list_index += 1;
        }
    }

    /// Reads from `offset`: how many bytes there were, fewer only at the file's end.
    pub fn read(&mut self, path: &str, mut offset: u32, to: &mut [u8]) -> Done<usize> {
        self.open(path)?;
        crate::app::feed();
        let n = to.len().min(self.open.size.saturating_sub(offset) as usize);
        let mut to = &mut to[..n];
        while !to.is_empty() {
            let sector = self.sector_at(offset)?;
            let in_sector = offset as usize % SECTOR;
            let run = self.volume.run(offset, to);
            let part = if run > 0 { run * SECTOR } else { (SECTOR - in_sector).min(to.len()) };
            let (now, rest) = to.split_at_mut(part);
            if run > 0 {
                // The card's DMA goes straight to the target.
                if !self.volume.read_run(sector, now) {
                    return Err(READ_ERROR.into());
                }
            } else {
                self.load(sector)?;
                now.copy_from_slice(&self.volume.block.0[in_sector..in_sector + part]);
            }
            to = rest;
            offset += part as u32;
        }
        Ok(n)
    }

    /// Writes at `offset`, and the file grows if that goes past its end. Between its old end and `offset`, it has
    /// whatever was on the card there. All of it is written or, if the card is full, none.
    pub fn write(&mut self, path: &str, mut offset: u32, mut from: &[u8]) -> Done<()> {
        self.open(path)?;
        if self.open.read_only {
            return Err(Fail::Denied);
        }
        crate::app::feed();
        if from.is_empty() {
            return Ok(());
        }
        let end = offset.checked_add(from.len() as u32).ok_or(Fail::Full)?;
        self.room_for(end)?;
        self.open.changed = true;
        while !from.is_empty() {
            let sector = self.sector_at(offset)?;
            let in_sector = offset as usize % SECTOR;
            let run = self.volume.run(offset, from);
            let part = if run > 0 { run * SECTOR } else { (SECTOR - in_sector).min(from.len()) };
            let (now, rest) = from.split_at(part);
            if run > 0 {
                if self.held >= sector && self.held - sector < run as u32 {
                    self.held = 0;
                }
                if !self.volume.write_run(sector, now) {
                    return Err(WRITE_ERROR.into());
                }
            } else {
                if part != SECTOR {
                    self.load(sector)?;
                }
                self.held = 0;
                self.volume.block.0[in_sector..in_sector + part].copy_from_slice(now);
                self.store(sector)?;
            }
            from = rest;
            offset += part as u32;
        }
        self.open.size = self.open.size.max(end);
        Ok(())
    }

    /// Makes an empty file, or a folder.
    pub fn create(&mut self, path: &str, folder: bool) -> Done<()> {
        self.forget()?;
        let (parent, name) = self.parent(path, 0)?;
        if self.find(parent, name)?.is_some() {
            return Err(Fail::Exists);
        }
        let mut start = 0;
        if folder {
            self.held = 0;
            start = self.volume.blank_folder(parent)?;
        }
        let mut entry = [0u8; ENTRY];
        put_entry(&mut entry, &[b' '; 11], if folder { ATTR_FOLDER } else { ATTR_ARCHIVE }, start, 0);
        let added = self.add(parent, name, entry, None);
        // With no room for the name, nothing has the new folder's cluster.
        if matches!(added, Err(Fail::Full | Fail::Denied)) {
            self.volume.release(start)?;
        }
        added?;
        Ok(self.commit()?)
    }

    /// Makes a file this long: cut, or grown with whatever was on the card there.
    pub fn truncate(&mut self, path: &str, size: u32) -> Done<()> {
        self.open(path)?;
        if self.open.read_only {
            return Err(Fail::Denied);
        }
        if size >= self.open.size {
            self.room_for(size)?;
            self.open.changed = true;
            self.open.size = size;
            self.sync()?;
            return Ok(self.commit()?);
        }
        let keep = size.div_ceil(self.volume.cluster_bytes());
        let mut rest = self.open.start;
        if keep == 0 {
            self.open.start = 0;
            self.open.cluster = 0;
        } else {
            if self.seek(keep - 1)? != keep - 1 {
                return Err(READ_ERROR.into());
            }
            rest = self.volume.next(self.open.cluster);
        }
        // The entry first, then its chain's end, then what's after that is free.
        self.open.size = size;
        self.open.changed = true;
        self.sync()?;
        if self.volume.cluster_ok(rest) {
            if keep != 0 && !self.volume.set_next(self.open.cluster, END_OF_CHAIN) {
                return Err(WRITE_ERROR.into());
            }
            self.flush_fat()?;
            self.volume.release(rest)?;
        }
        Ok(self.commit()?)
    }

    /// Removes a file, or a folder with nothing in it.
    pub fn remove(&mut self, path: &str) -> Done<()> {
        self.forget()?;
        let found = self.item(path)?;
        let start = entry_start(&found.entry);
        if found.entry[11] & ATTR_READ_ONLY != 0 {
            return Err(Fail::Denied);
        }
        if found.is_folder() && self.next(&mut Place::start(start))?.is_some() {
            return Err(Fail::NotEmpty);
        }
        self.erase(&found.run)?;
        self.volume.release(start)?;
        Ok(self.commit()?)
    }

    /// Renames a file or folder, also into another folder. Only its own name can be there already, to change its case.
    pub fn rename(&mut self, from: &str, to: &str) -> Done<()> {
        self.forget()?;
        let old = self.item(from)?;
        let start = entry_start(&old.entry);
        if old.is_folder() && !self.volume.cluster_ok(start) {
            return Err(BAD_FOLDER.into());
        }
        let (parent, name) = self.parent(to, if old.is_folder() { start } else { 0 })?;
        if self.find(parent, name)?.is_some_and(|there| there.run.short() != old.run.short()) {
            return Err(Fail::Exists);
        }
        let gone = self.add(parent, name, old.entry, Some(&old))?;
        if old.is_folder() && parent != old.folder {
            let sector = self.volume.cluster_sector(start);
            self.load(sector)?;
            let up = &mut self.volume.block.0[ENTRY..2 * ENTRY];
            if up[..11] == *b"..         " {
                let up_to = if parent == self.volume.root { 0 } else { parent };
                put16(up, 20, (up_to >> 16) as u16);
                put16(up, 26, up_to as u16);
                self.store(sector)?;
            }
        }
        if !gone {
            self.erase(&old.run)?;
        }
        Ok(self.commit()?)
    }

    /// The volume's size and what's free, in KB.
    pub fn space(&mut self) -> Result<(u32, u32)> {
        if self.free == NO_COUNT {
            // The card doesn't say: counted once.
            let mut free = 0u32;
            for c in 2..self.volume.clusters + 2 {
                if c & 0xfff == 0 {
                    crate::app::feed();
                }
                free += u32::from(self.volume.free(c)?);
            }
            self.free = free.wrapping_sub(self.volume.freed as u32);
        }
        let free = self.free.wrapping_add(self.volume.freed as u32).min(self.volume.clusters);
        let kb = |clusters: u32| if self.volume.per_cluster == 1 { clusters / 2 } else { clusters * (self.volume.per_cluster / 2) };
        Ok((kb(self.volume.clusters), kb(free)))
    }

    /// For a long file about to be written: it goes where there's this much free in a row (Volume::seek_stretch).
    pub fn seek_stretch(&mut self, kb: u32) -> Result<()> {
        self.volume.seek_stretch((kb * 2).div_ceil(self.volume.per_cluster))
    }

    /// What was written, safe on the card: the open file's size, the FAT and the count of free clusters.
    pub fn flush(&mut self) -> Result<()> {
        self.sync()?;
        self.commit()
    }
}

impl Default for Files {
    fn default() -> Self {
        Self::new()
    }
}
