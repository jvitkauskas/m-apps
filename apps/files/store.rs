// SPDX-License-Identifier: MIT
//! The card's files for the app: a folder's list, sorted, and what changes the card: a new folder, renaming, moving,
//! copying and deleting, with whole folders too. Nothing here ever writes over a file. A copy is made under a name of
//! its own ([`PARTIAL`]) and gets its real one once it's whole, so what has a real name is never half a copy.
use kit::fat::files::{Fail, Files, Info, PATH_BYTES};

/// The most a folder's list holds, and the room for their names.
pub const MOST: usize = 800;
pub const NAME_ROOM: usize = 24 * 1024;
/// How deep a folder copied may go.
const DEEPEST: usize = 16;
/// What a copy is called until it's whole.
pub const PARTIAL: &str = "~copying.tmp";
/// The launcher, the apps and the slots: looked at and copied from, never changed.
const KEPT: &str = "MBOOT";

/// A path of the card: "" is the root, and names have / between them.
#[derive(Clone, Copy)]
pub struct Path {
    n: usize,
    b: [u8; PATH_BYTES],
}

impl PartialEq for Path {
    fn eq(&self, other: &Path) -> bool {
        self.text() == other.text()
    }
}

impl Path {
    pub const ROOT: Path = Path { n: 0, b: [0; PATH_BYTES] };

    /// Only whole UTF-8 is ever put in.
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }

    pub fn is_root(&self) -> bool {
        self.n == 0
    }

    /// Into a folder, or a file in this one. False if there's no room for it.
    pub fn push(&mut self, name: &str) -> bool {
        let slash = usize::from(self.n != 0);
        if name.is_empty() || self.n + slash + name.len() > PATH_BYTES {
            return false;
        }
        if slash != 0 {
            self.b[self.n] = b'/';
        }
        self.b[self.n + slash..][..name.len()].copy_from_slice(name.as_bytes());
        self.n += slash + name.len();
        true
    }

    pub fn with(&self, name: &str) -> Result<Path, Fail> {
        let mut p = *self;
        if p.push(name) { Ok(p) } else { Err(Fail::BadName) }
    }

    /// Up a folder.
    pub fn pop(&mut self) {
        self.n = self.text().rfind('/').unwrap_or(0);
    }

    pub fn parent(&self) -> Path {
        let mut p = *self;
        p.pop();
        p
    }

    /// The last name.
    pub fn leaf(&self) -> &str {
        self.text().rsplit('/').next().unwrap_or("")
    }

    /// Whether it's this folder or somewhere in it.
    pub fn within(&self, folder: &Path) -> bool {
        let (p, f) = (self.text().as_bytes(), folder.text().as_bytes());
        f.is_empty() || p.len() >= f.len() && p[..f.len()].eq_ignore_ascii_case(f) && (p.len() == f.len() || p[f.len()] == b'/')
    }

    /// Whether it's to be left as it is: /MBOOT and what's in it.
    pub fn kept(&self) -> bool {
        self.text().split('/').next().unwrap_or("").eq_ignore_ascii_case(KEPT)
    }
}

/// A name's ending, without its dot, as in "WAV"; none for one that only starts with a dot.
pub fn ending(name: &str) -> &str {
    match name.rfind('.') {
        Some(at) if at > 0 => &name[at + 1..],
        _ => "",
    }
}

/// A name without its ending and the ending's dot.
pub fn stem(name: &str) -> &str {
    let e = ending(name);
    if e.is_empty() { name } else { &name[..name.len() - e.len() - 1] }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Folder,
    Sound,
    Song,
    Text,
    Other,
}

pub fn kind(name: &str, folder: bool) -> Kind {
    const TEXT: [&str; 10] = ["TXT", "MD", "MARKDOWN", "LOG", "CSV", "TSV", "JSON", "INI", "CFG", "NFO"];
    let is = |e: &str| ending(name).eq_ignore_ascii_case(e);
    if folder {
        Kind::Folder
    } else if is("WAV") {
        Kind::Sound
    } else if is("MP3") {
        Kind::Song
    } else if TEXT.iter().any(|e| is(e)) {
        Kind::Text
    } else {
        Kind::Other
    }
}

/// What a computer leaves on a card, which the list leaves out.
fn hidden(name: &str) -> bool {
    name.starts_with('.') || name.eq_ignore_ascii_case("System Volume Information")
}

/// The detail beside a name (a folder's count, a sound's length) hasn't been looked up yet.
pub const UNKNOWN: u32 = u32::MAX;

#[derive(Clone, Copy)]
pub struct Item {
    at: u16,
    n: u16,
    pub kind: Kind,
    pub size: u32,
    pub detail: u32,
}

impl Item {
    const NONE: Item = Item { at: 0, n: 0, kind: Kind::Folder, size: 0, detail: 0 };
}

/// A folder's list: folders first, then files, each by name.
pub struct List {
    items: [Item; MOST],
    names: [u8; NAME_ROOM],
    count: usize,
    used: usize,
    /// There are more than there's room for, or names too long to open.
    pub cut: bool,
}

/// By name as people sort them: whatever the case, and 2 before 10.
fn by_name(a: &[u8], b: &[u8]) -> core::cmp::Ordering {
    use core::cmp::Ordering::Equal;
    let (mut i, mut k) = (0, 0);
    loop {
        let (Some(&x), Some(&y)) = (a.get(i), b.get(k)) else { return (a.len() - i).cmp(&(b.len() - k)) };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let digits = |s: &[u8], mut at: usize| {
                while s.get(at) == Some(&b'0') {
                    at += 1;
                }
                let start = at;
                while s.get(at).is_some_and(u8::is_ascii_digit) {
                    at += 1;
                }
                (start, at)
            };
            let ((a0, a1), (b0, b1)) = (digits(a, i), digits(b, k));
            let order = (a1 - a0).cmp(&(b1 - b0)).then_with(|| a[a0..a1].cmp(&b[b0..b1]));
            if order != Equal {
                return order;
            }
            (i, k) = (a1, b1);
            continue;
        }
        // A dot first, so that "loop.wav" comes before "loop 2.wav".
        let rank = |c: u8| if c == b'.' { 0 } else { c.to_ascii_lowercase() };
        let order = rank(x).cmp(&rank(y));
        if order != Equal {
            return order;
        }
        (i, k) = (i + 1, k + 1);
    }
}

impl List {
    /// All zeros but for what read() sets, so a static of it takes no room in the app's file.
    pub const fn new() -> List {
        List { items: [Item::NONE; MOST], names: [0; NAME_ROOM], count: 0, used: 0, cut: false }
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn item(&self, i: usize) -> &Item {
        &self.items[..self.count][i]
    }

    pub fn set_detail(&mut self, i: usize, detail: u32) {
        self.items[..self.count][i].detail = detail;
    }

    pub fn name(&self, i: usize) -> &str {
        let e = self.item(i);
        core::str::from_utf8(&self.names[usize::from(e.at)..][..usize::from(e.n)]).unwrap_or("")
    }

    /// Where a name is, or None.
    pub fn find(&self, name: &str) -> Option<usize> {
        (0..self.count).find(|&i| self.name(i).eq_ignore_ascii_case(name))
    }

    pub fn read(&mut self, files: &mut Files, folder: &Path, only_folders: bool) -> Result<(), Fail> {
        (self.count, self.used, self.cut) = (0, 0, false);
        let mut index = 0;
        let mut name = [0u8; PATH_BYTES];
        while let Some((n, info)) = files.list(folder.text(), index, &mut name)? {
            index += 1;
            if index % 64 == 0 {
                kit::app::feed();
            }
            let text = core::str::from_utf8(&name[..n]).unwrap_or("");
            if n != 0 && (hidden(text) || only_folders && !info.folder) {
                continue;
            }
            if n == 0 || self.count == MOST || self.used + n > NAME_ROOM {
                self.cut = true;
                continue;
            }
            self.names[self.used..][..n].copy_from_slice(&name[..n]);
            self.items[self.count] = Item {
                at: self.used as u16,
                n: n as u16,
                kind: kind(text, info.folder),
                size: info.size,
                detail: UNKNOWN,
            };
            self.used += n;
            self.count += 1;
        }
        let names = &self.names;
        self.items[..self.count].sort_unstable_by(|a, b| {
            let name = |i: &Item| &names[usize::from(i.at)..][..usize::from(i.n)];
            (b.kind == Kind::Folder).cmp(&(a.kind == Kind::Folder)).then_with(|| by_name(name(a), name(b)))
        });
        Ok(())
    }
}

/// How many a folder holds of what the list would show, up to 999.
pub fn count(files: &mut Files, folder: &Path) -> Result<u32, Fail> {
    let (mut index, mut n) = (0, 0);
    let mut name = [0u8; PATH_BYTES];
    while n < 999
        && let Some((length, _)) = files.list(folder.text(), index, &mut name)?
    {
        index += 1;
        if index % 64 == 0 {
            kit::app::feed();
        }
        n += u32::from(length == 0 || !hidden(core::str::from_utf8(&name[..length]).unwrap_or("")));
    }
    Ok(n)
}

/// What a file or folder comes to.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Sum {
    pub files: u32,
    pub kb: u32,
}

impl Sum {
    fn add(&mut self, size: u32) {
        self.files += 1;
        self.kb = self.kb.saturating_add(size.div_ceil(1024));
    }
}

/// Why something stopped.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stop {
    Fail(Fail),
    /// Something of that name is there.
    Taken,
    /// Into itself.
    Inside,
    TooDeep,
    /// By the person, partway.
    Cancelled,
}

impl From<Fail> for Stop {
    fn from(f: Fail) -> Stop {
        if f == Fail::Exists { Stop::Taken } else { Stop::Fail(f) }
    }
}

type Done<T> = Result<T, Stop>;

/// Everything in a folder, a name at a time, a folder before what's in it.
struct Tour {
    path: Path,
    index: [u32; DEEPEST],
    depth: usize,
}

impl Tour {
    fn of(folder: &Path) -> Tour {
        Tour { path: *folder, index: [0; DEEPEST], depth: 0 }
    }

    /// The next one. In a folder it gives, the tour goes on inside it.
    fn next(&mut self, files: &mut Files) -> Done<Option<(Path, Info)>> {
        let mut name = [0u8; PATH_BYTES];
        loop {
            kit::app::feed();
            let Some((n, info)) = files.list(self.path.text(), self.index[self.depth], &mut name)? else {
                if self.depth == 0 {
                    return Ok(None);
                }
                self.depth -= 1;
                self.path.pop();
                continue;
            };
            self.index[self.depth] += 1;
            let found = self.path.with(core::str::from_utf8(&name[..n]).unwrap_or(""))?;
            if info.folder {
                if self.depth + 1 == DEEPEST {
                    return Err(Stop::TooDeep);
                }
                self.depth += 1;
                self.index[self.depth] = 0;
                self.path = found;
            }
            return Ok(Some((found, info)));
        }
    }
}

/// What a file or a whole folder comes to.
pub fn measure(files: &mut Files, path: &Path) -> Done<Sum> {
    let mut sum = Sum::default();
    let info = files.info(path.text())?;
    if !info.folder {
        sum.add(info.size);
        return Ok(sum);
    }
    let mut tour = Tour::of(path);
    while let Some((_, info)) = tour.next(files)? {
        if !info.folder {
            sum.add(info.size);
        }
    }
    Ok(sum)
}

/// Deletes a file, or a folder with all that's in it, a file at a time. `each` hears of each one gone, and stops it by
/// returning false: what's gone by then stays gone.
pub fn delete(files: &mut Files, path: &Path, each: &mut dyn FnMut() -> bool) -> Done<()> {
    if path.is_root() {
        return Err(Fail::Denied.into());
    }
    if !files.info(path.text())?.folder {
        files.remove(path.text())?;
        each();
        return Ok(());
    }
    let mut at = *path;
    let mut name = [0u8; PATH_BYTES];
    loop {
        kit::app::feed();
        // Always the first one left, so nothing has to be remembered on the way.
        match files.list(at.text(), 0, &mut name)? {
            Some((n, info)) => {
                let found = at.with(core::str::from_utf8(&name[..n]).unwrap_or(""))?;
                if info.folder {
                    at = found;
                    continue;
                }
                files.remove(found.text())?;
                if !each() {
                    return Err(Stop::Cancelled);
                }
            }
            None => {
                files.remove(at.text())?;
                if at == *path {
                    return Ok(());
                }
                at.pop();
            }
        }
    }
}

/// Moves or renames. Never over something else.
pub fn move_to(files: &mut Files, from: &Path, to: &Path) -> Done<()> {
    if to.within(from) && from.text().len() != to.text().len() {
        return Err(Stop::Inside);
    }
    Ok(files.rename(from.text(), to.text())?)
}

/// The path for a copy of `name` in a folder: its own name or, if that's taken, with a number: "loop 2.wav".
pub fn free_name(files: &mut Files, folder: &Path, name: &str) -> Done<Path> {
    let (stem, dot) = name.split_at(stem(name).len());
    for n in 1..=99u8 {
        let mut path = *folder;
        let number = [b' ', b'0' + n / 10, b'0' + n % 10];
        let number: &[u8] = if n < 10 { &[b' ', b'0' + n] } else { &number };
        let mut new = [0u8; PATH_BYTES];
        let parts = [stem.as_bytes(), if n == 1 { b"" } else { number }, dot.as_bytes()];
        let mut at = 0;
        for p in parts {
            new.get_mut(at..at + p.len()).ok_or(Fail::BadName)?.copy_from_slice(p);
            at += p.len();
        }
        if !path.push(core::str::from_utf8(&new[..at]).unwrap_or("")) {
            return Err(Fail::BadName.into());
        }
        match files.info(path.text()) {
            Err(Fail::NotFound) => return Ok(path),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
    }
    Err(Stop::Taken)
}

fn copy_file(files: &mut Files, from: &Path, to: &Path, size: u32, room: &mut [u8], each: &mut dyn FnMut(u32) -> bool) -> Done<()> {
    files.create(to.text(), false)?;
    let mut at = 0;
    while at < size {
        let n = files.read(from.text(), at, room)?;
        if n == 0 {
            return Err(Fail::NotFound.into());
        }
        files.write(to.text(), at, &room[..n])?;
        at += n as u32;
        if !each(n as u32) {
            return Err(Stop::Cancelled);
        }
    }
    Ok(())
}

fn copy_all(files: &mut Files, from: &Path, to: &Path, room: &mut [u8], each: &mut dyn FnMut(u32) -> bool) -> Done<()> {
    let info = files.info(from.text())?;
    if !info.folder {
        return copy_file(files, from, to, info.size, room, each);
    }
    files.create(to.text(), true)?;
    let mut tour = Tour::of(from);
    while let Some((path, info)) = tour.next(files)? {
        let target = to.with(path.text()[from.text().len()..].trim_start_matches('/'))?;
        if info.folder {
            files.create(target.text(), true)?;
        } else {
            copy_file(files, &path, &target, info.size, room, each)?;
        }
    }
    Ok(())
}

/// Copies a file or a whole folder into a folder, and says what the copy is called. `each` hears the bytes copied, and
/// stops it by returning false. Stopped or failed, what was copied is taken away again. `room` is best big: each
/// turn between reading and writing looks both paths up.
pub fn copy(files: &mut Files, from: &Path, folder: &Path, room: &mut [u8], each: &mut dyn FnMut(u32) -> bool) -> Done<Path> {
    if folder.within(from) {
        return Err(Stop::Inside);
    }
    let (_, free) = files.space().map_err(Fail::from)?;
    if measure(files, from)?.kb > free {
        return Err(Fail::Full.into());
    }
    let to = free_name(files, folder, from.leaf())?;
    let partial = folder.with(PARTIAL)?;
    // One left by a copy the power went in.
    clear(files, &partial)?;
    let made = copy_all(files, from, &partial, room, each)
        .and_then(|()| Ok(files.flush().map_err(Fail::from)?))
        .and_then(|()| Ok(files.rename(partial.text(), to.text())?));
    if let Err(e) = made {
        // What stopped it is what there is to say, whether or not this works.
        let _ = clear(files, &partial);
        return Err(e);
    }
    Ok(to)
}

fn clear(files: &mut Files, partial: &Path) -> Done<()> {
    match delete(files, partial, &mut || true) {
        Err(Stop::Fail(Fail::NotFound)) => Ok(()),
        r => r,
    }
}

/// Whether a name typed on the keys can be one: FAT drops spaces and dots at the end.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty() && !name.starts_with([' ', '.']) && !name.ends_with([' ', '.'])
}

pub fn say(stop: Stop) -> &'static str {
    match stop {
        Stop::Taken => "That name is taken",
        Stop::Inside => "Not into itself",
        Stop::TooDeep => "Too many folders deep",
        Stop::Cancelled => "Stopped",
        Stop::Fail(f) => match f {
            Fail::NotFound | Fail::NoPath => "It isn't there any more",
            Fail::BadName => "The name is too long",
            Fail::Exists => "That name is taken",
            Fail::NotEmpty => "The folder isn't empty",
            Fail::Denied => "It's read-only",
            Fail::Full => "The card is full",
            Fail::Card(e) => e,
        },
    }
}
