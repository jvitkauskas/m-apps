// SPDX-License-Identifier: MIT
//! What Files does with the keys: the lists, a file's page, the reader, typing a name, and moving and copying. It
//! touches the card, but no other hardware, so the whole of it also runs on a computer (tests/filesapp_host.rs).
use crate::look::{Icon, LIST_ROWS, Line, ListRow, Model, NOTE_BAD, NOTE_CARE, NOTE_GOOD, PEAKS, Page};
use crate::store::{self, Kind, List, Path, Stop, Sum, UNKNOWN};
use crate::text::{AFTER, BEFORE, MOST_ROWS, Place, Reader, Row};
use crate::wav::Wave;
use kit::canvas::DIM;
use kit::fat::files::{Files, Info};
use kit::textentry;

/// How long PLAY is held for the options of what's marked, and to delete.
const OPTIONS_MS: u32 = 500;
const DELETE_MS: u32 = 2000;
const BLINK_MS: u32 = 500;
/// How long a note stays in the bar.
const NOTE_MS: u32 = 4000;
/// The longest name typed.
const NAME_MOST: usize = 60;
/// The part of a file the reader has in memory, which is also what's copied at a time.
pub const ROOM: usize = 32 * 1024;

/// What the keys did since the last tick.
#[derive(Clone, Copy, Default)]
pub struct Input {
    pub ms: u32,
    pub prev: bool,
    pub next: bool,
    /// SELECT's clicks.
    pub clicks: i32,
    pub back: bool,
    /// PLAY went down, came up, and how long it's been down.
    pub play: bool,
    pub play_up: bool,
    pub play_ms: u32,
    /// The piano keys pressed and held, and what they type.
    pub pressed: u32,
    pub held: u32,
    pub layer: u32,
}

/// What the app should do, which this can't.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Want {
    Nothing,
    Leave,
    /// Play what's open, from its start.
    Start,
    /// Pause, or go on.
    Toggle,
    Stop,
}

/// The sound's state, from the app.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Sounding {
    pub on: bool,
    pub paused: bool,
    pub seconds: u32,
    pub total: u32,
    pub kbps: u32,
    /// Out of PEAKS.
    pub played: u32,
}

/// Work on the way, for the screen.
pub struct Work {
    pub title: &'static str,
    pub line: Line,
    pub percent: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    List,
    File,
    Reader,
    Rename,
    NewFolder,
}

/// What a row of the list is.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Here,
    Item(usize),
    NewFolder,
}

/// Done on the next tick, once the sound has stopped and the screen shows what's coming.
#[derive(Clone, Copy, PartialEq)]
enum Job {
    Measure,
    Delete,
    Place,
}

/// What's being moved or copied, and to where it goes back if it isn't.
#[derive(Clone, Copy)]
struct Placing {
    from: Path,
    copy: bool,
}

pub struct Browser<'a> {
    files: &'a mut Files,
    list: &'a mut List,
    room: &'a mut [u8; ROOM],
    rows: &'a mut [Row; MOST_ROWS],
    board: u32,
    view: View,
    folder: Path,
    marked: usize,
    top: usize,
    placing: Option<Placing>,
    /// The file or folder whose page is shown.
    open: Path,
    info: Info,
    kind: Kind,
    wave: Option<Wave>,
    peaks: [u8; PEAKS],
    sum: Option<Sum>,
    button: usize,
    hold: u32,
    pub sounding: Sounding,
    /// PLAY went down in this view, so letting it go counts here.
    armed: bool,
    typed: [u8; NAME_MOST + 1],
    layer: u32,
    held: u32,
    blink: u32,
    note: Option<(&'static str, u16)>,
    note_ms: u32,
    job: Option<Job>,
    free_kb: Option<u32>,
    /// The reader: where it is, and the part of the file in `room`.
    place: Place,
    base: u32,
    have: usize,
    lines: usize,
    end: bool,
}

impl<'a> Browser<'a> {
    pub fn new(
        files: &'a mut Files,
        list: &'a mut List,
        room: &'a mut [u8; ROOM],
        rows: &'a mut [Row; MOST_ROWS],
        board: u32,
    ) -> Browser<'a> {
        Browser {
            files,
            list,
            room,
            rows,
            board,
            view: View::List,
            folder: Path::ROOT,
            marked: 0,
            top: 0,
            placing: None,
            open: Path::ROOT,
            info: Info::default(),
            kind: Kind::Other,
            wave: None,
            peaks: [0; PEAKS],
            sum: None,
            button: 0,
            hold: 0,
            sounding: Sounding::default(),
            armed: false,
            typed: [0; NAME_MOST + 1],
            layer: 0,
            held: 0,
            blink: 0,
            note: None,
            note_ms: 0,
            job: None,
            free_kb: None,
            place: Place::default(),
            base: 0,
            have: 0,
            lines: 0,
            end: false,
        }
    }

    /// Reads the card's root. Its error is there to show if this can't.
    pub fn start(&mut self) -> Result<(), &'static str> {
        self.list.read(self.files, &self.folder, false).map_err(|e| store::say(e.into()))
    }

    pub fn files(&mut self) -> &mut Files {
        self.files
    }

    pub fn path(&self) -> &Path {
        &self.open
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn wave(&self) -> Option<Wave> {
        self.wave
    }

    pub fn typing(&self) -> bool {
        matches!(self.view, View::Rename | View::NewFolder)
    }

    fn say(&mut self, what: &'static str, colour: u16) {
        (self.note, self.note_ms) = (Some((what, colour)), 0);
    }

    fn fail(&mut self, stop: Stop) {
        self.say(store::say(stop), if stop == Stop::Cancelled { NOTE_CARE } else { NOTE_BAD });
    }

    // ---- the list ----

    /// Something can be put or made in this folder.
    fn open_to(&self) -> bool {
        !self.folder.kept()
    }

    fn count(&self) -> usize {
        self.list.count() + usize::from(self.open_to()) * (1 + usize::from(self.placing.is_some()))
    }

    fn at(&self, row: usize) -> At {
        let first = usize::from(self.open_to() && self.placing.is_some());
        if row < first {
            At::Here
        } else if row - first < self.list.count() {
            At::Item(row - first)
        } else {
            At::NewFolder
        }
    }

    fn mark(&mut self, row: usize) {
        let count = self.count();
        self.marked = row.min(count.saturating_sub(1));
        // The one before it and the one after are shown too, if there are any.
        let (low, high) = ((self.marked + 2).saturating_sub(LIST_ROWS), self.marked.saturating_sub(1));
        self.top = self.top.clamp(low.min(high), high).min(count.saturating_sub(LIST_ROWS));
    }

    /// Reads the folder again, and marks what has this name, or else the row there was.
    fn read(&mut self, name: &str) {
        self.view = View::List;
        self.free_kb = None;
        if let Err(e) = self.list.read(self.files, &self.folder, self.placing.is_some()) {
            self.fail(e.into());
        } else if self.list.cut {
            self.say("Some aren't shown: too many", NOTE_CARE);
        }
        let first = usize::from(self.open_to() && self.placing.is_some());
        let row = self.list.find(name).map_or(self.marked, |i| i + first);
        self.mark(row);
    }

    fn enter(&mut self, folder: Path) {
        self.folder = folder;
        (self.marked, self.top) = (0, 0);
        self.read("");
    }

    /// Up a folder. False at the root.
    fn up(&mut self) -> bool {
        if self.folder.is_root() {
            return false;
        }
        let was = self.folder;
        self.folder.pop();
        (self.marked, self.top) = (0, 0);
        self.read(was.leaf());
        true
    }

    /// Back to where what was to be moved or copied is.
    fn unplace(&mut self) {
        if let Some(p) = self.placing.take() {
            self.folder = p.from.parent();
            (self.marked, self.top) = (0, 0);
            self.read(p.from.leaf());
        }
    }

    fn tick_list(&mut self, i: &Input) -> Want {
        let count = self.count();
        if i.clicks != 0 && count != 0 {
            self.mark(self.marked.saturating_add_signed(i.clicks as isize));
        } else if i.prev && count != 0 {
            self.mark(if self.marked != 0 { self.marked - 1 } else { count - 1 });
        } else if i.next && count != 0 {
            self.mark(if self.marked + 1 < count { self.marked + 1 } else { 0 });
        } else if i.back {
            if self.up() {
                return Want::Nothing;
            }
            if self.placing.is_some() {
                self.unplace();
                return Want::Nothing;
            }
            return Want::Leave;
        } else if self.armed && count != 0 {
            let at = self.at(self.marked);
            let long = i.play_ms >= OPTIONS_MS && self.placing.is_none();
            if !long && !i.play_up {
                return Want::Nothing;
            }
            self.armed = false;
            match at {
                At::Here => {
                    // Shown before it starts, as it can take a while.
                    self.job = Some(Job::Place);
                }
                At::NewFolder => {
                    self.typed = [0; NAME_MOST + 1];
                    self.view = View::NewFolder;
                    self.blink = 0;
                }
                At::Item(n) => {
                    let (kind, path) = (self.list.item(n).kind, self.folder.with(self.list.name(n)));
                    match path {
                        Err(e) => self.fail(e.into()),
                        Ok(p) if kind == Kind::Folder && !long => self.enter(p),
                        Ok(p) => return self.show(p, long),
                    }
                }
            }
        }
        Want::Nothing
    }

    /// Looks up what's beside one of the names shown, one a tick, so the keys don't wait.
    fn look_up(&mut self) {
        if self.free_kb.is_none() {
            self.free_kb = Some(self.files.space().map_or(0, |(_, free)| free));
            return;
        }
        for row in self.top..(self.top + LIST_ROWS).min(self.count()) {
            let At::Item(n) = self.at(row) else { continue };
            let item = *self.list.item(n);
            if item.detail != UNKNOWN || !matches!(item.kind, Kind::Folder | Kind::Sound) {
                continue;
            }
            let Ok(path) = self.folder.with(self.list.name(n)) else { continue };
            let detail = if item.kind == Kind::Folder {
                store::count(self.files, &path).unwrap_or(0)
            } else {
                Wave::read(self.files, path.text()).ok().flatten().map_or(0, |w| w.seconds())
            };
            self.list.set_detail(n, detail.min(UNKNOWN - 1));
            return;
        }
    }

    // ---- a file's page ----

    /// Opens a file: a sound plays and a text is read, unless it's its options that are wanted.
    fn show(&mut self, path: Path, options: bool) -> Want {
        match self.files.info(path.text()) {
            Err(e) => {
                self.fail(e.into());
                return Want::Nothing;
            }
            Ok(info) => self.info = info,
        }
        self.open = path;
        self.kind = store::kind(path.leaf(), self.info.folder);
        (self.button, self.hold, self.wave, self.sum) = (0, 0, None, None);
        self.sounding = Sounding::default();
        self.view = View::File;
        match self.kind {
            Kind::Sound => {
                let mut peaks = [0; PEAKS];
                let read = Wave::read(self.files, path.text()).and_then(|w| {
                    if let Some(w) = &w {
                        w.peaks(self.files, path.text(), &mut peaks)?;
                    }
                    Ok(w)
                });
                self.peaks = peaks;
                match read {
                    Ok(Some(w)) => {
                        self.wave = Some(w);
                        return if options { Want::Nothing } else { Want::Start };
                    }
                    Ok(None) => self.say("Not a kind of WAV this plays", NOTE_CARE),
                    Err(e) => self.fail(e.into()),
                }
            }
            Kind::Song if !options => return Want::Start,
            Kind::Text if !options => self.read_text(),
            Kind::Folder => self.job = Some(Job::Measure),
            _ => {}
        }
        Want::Nothing
    }

    /// The page's buttons, "" for none.
    fn buttons(&self) -> [&'static str; 6] {
        let first = match self.kind {
            Kind::Folder => "Open",
            Kind::Text => "Read",
            Kind::Sound if self.wave.is_none() => "",
            Kind::Sound | Kind::Song if self.sounding.on && !self.sounding.paused => "Pause",
            Kind::Sound | Kind::Song => "Play",
            Kind::Other => "",
        };
        let all: &[&'static str] =
            if self.open.kept() { &[first, "Copy", "Back"] } else { &[first, "Rename", "Move", "Copy", "Delete", "Back"] };
        let mut out = [""; 6];
        for (to, b) in out.iter_mut().zip(all.iter().filter(|b| !b.is_empty())) {
            *to = b;
        }
        out
    }

    fn tick_file(&mut self, i: &Input) -> Want {
        let buttons = self.buttons();
        let count = buttons.iter().filter(|b| !b.is_empty()).count();
        self.button = self.button.min(count - 1);
        let on = buttons[self.button];
        self.hold = 0;
        if i.back {
            self.view = View::List;
            return Want::Stop;
        }
        if i.clicks != 0 {
            self.button = self.button.saturating_add_signed(i.clicks as isize).min(count - 1);
            self.armed = false;
        } else if i.prev {
            self.button = if self.button != 0 { self.button - 1 } else { count - 1 };
            self.armed = false;
        } else if i.next {
            self.button = if self.button + 1 < count { self.button + 1 } else { 0 };
            self.armed = false;
        } else if on == "Delete" && self.armed && i.play_ms != 0 {
            // Held long enough, it's gone. Let go sooner, it isn't.
            self.hold = i.play_ms * 100 / DELETE_MS;
            if i.play_ms >= DELETE_MS {
                self.armed = false;
                self.hold = 100;
                self.job = Some(Job::Delete);
                return Want::Stop;
            }
        } else if i.play && self.armed {
            match on {
                "Play" | "Pause" => return if self.sounding.on { Want::Toggle } else { Want::Start },
                "Open" => {
                    self.armed = false;
                    self.enter(self.open);
                }
                "Read" => {
                    self.armed = false;
                    self.read_text();
                }
                "Rename" => {
                    self.armed = false;
                    self.typed = [0; NAME_MOST + 1];
                    let name = self.open.leaf();
                    let name = if self.info.folder { name } else { store::stem(name) };
                    crate::text::plain_name(name, &mut self.typed[..NAME_MOST]);
                    // What the font shows as ? isn't a name's.
                    let n = self.typed.iter().take_while(|&&c| c != 0 && c != b'?').count();
                    self.typed[n..].fill(0);
                    self.view = View::Rename;
                    self.blink = 0;
                    return Want::Stop;
                }
                "Move" | "Copy" => {
                    self.armed = false;
                    self.placing = Some(Placing { from: self.open, copy: on == "Copy" });
                    let from = self.open.parent();
                    // Nothing can be put in there, so it starts at the root.
                    self.enter(if from.kept() { Path::ROOT } else { from });
                    return Want::Stop;
                }
                "Back" => {
                    self.armed = false;
                    self.view = View::List;
                    return Want::Stop;
                }
                _ => {}
            }
        }
        Want::Nothing
    }

    // ---- reading ----

    fn read_text(&mut self) {
        self.view = View::Reader;
        (self.place, self.base, self.have) = (Place::default(), 0, 0);
        self.go(|_, _| Place::default());
    }

    /// Moves in the text and lays the page out, with the part of the file around it in memory.
    fn go(&mut self, to: impl Fn(&Reader<'_>, &mut [Row; MOST_ROWS]) -> Place) {
        let size = self.info.size;
        let markdown = {
            let e = store::ending(self.open.leaf());
            e.eq_ignore_ascii_case("MD") || e.eq_ignore_ascii_case("MARKDOWN")
        };
        let at = self.place.at;
        let ends = self.base + self.have as u32;
        if self.have == 0 || self.base > 0 && at < self.base + BEFORE || ends < size && at + AFTER > ends {
            self.base = at.saturating_sub(ROOM as u32 / 2) & !511;
            match self.files.read(self.open.text(), self.base, &mut self.room[..]) {
                Ok(n) => self.have = n,
                Err(e) => {
                    self.have = 0;
                    self.view = View::File;
                    self.fail(e.into());
                    return;
                }
            }
        }
        let reader = Reader { text: &self.room[..self.have], base: self.base, markdown };
        self.place = to(&reader, self.rows);
        (self.lines, self.end) = reader.page(self.place, self.rows);
    }

    fn tick_reader(&mut self, i: &Input) -> Want {
        if i.back {
            self.view = View::List;
        } else if i.play {
            self.armed = false;
            self.view = View::File;
            self.button = 0;
        } else if i.clicks != 0 {
            let (from, by) = (self.place, i.clicks);
            self.go(|r, rows| r.moved(from, by, rows));
        } else if i.prev || i.next {
            let (from, forward) = (self.place, i.next);
            self.go(|r, rows| r.paged(from, forward, rows));
        }
        Want::Nothing
    }

    // ---- typing a name ----

    fn typed(&self) -> &str {
        core::str::from_utf8(kit::fat::until_zero(&self.typed)).unwrap_or("")
    }

    fn tick_typing(&mut self, i: &Input) -> Want {
        (self.layer, self.held) = (i.layer, i.held);
        self.blink = (self.blink + i.ms) % (2 * BLINK_MS);
        if textentry::type_keys(&mut self.typed, NAME_MOST, i.pressed, i.layer) {
            self.blink = 0;
        }
        let rename = self.view == View::Rename;
        if i.back {
            self.view = if rename { View::File } else { View::List };
        } else if i.play {
            self.armed = false;
            if !store::name_ok(self.typed()) {
                self.say("Not a name a card can have", NOTE_BAD);
                return Want::Nothing;
            }
            match self.name_it(rename) {
                Err(e) => self.fail(e),
                Ok(to) => {
                    self.read(to.leaf());
                    self.say(if rename { "Renamed" } else { "Made" }, NOTE_GOOD);
                }
            }
        }
        Want::Nothing
    }

    fn name_it(&mut self, rename: bool) -> Result<Path, Stop> {
        let mut to = self.folder.with(self.typed())?;
        if !rename {
            self.files.create(to.text(), true)?;
            return Ok(to);
        }
        // A file keeps its ending, which says what it is.
        let ending = store::ending(self.open.leaf());
        if !self.info.folder && !ending.is_empty() {
            let mut name = [0u8; NAME_MOST + 256];
            let n = self.typed().len();
            name[..n].copy_from_slice(self.typed().as_bytes());
            name[n] = b'.';
            name[n + 1..][..ending.len()].copy_from_slice(ending.as_bytes());
            to = self.folder.with(core::str::from_utf8(&name[..n + 1 + ending.len()]).unwrap_or(""))?;
        }
        store::move_to(self.files, &self.open, &to)?;
        Ok(to)
    }

    // ---- work ----

    fn work(&mut self, job: Job, show: &mut dyn FnMut(&Work) -> bool) {
        match job {
            Job::Measure => match store::measure(self.files, &self.open) {
                Ok(sum) => self.sum = Some(sum),
                Err(e) => self.fail(e),
            },
            Job::Delete => {
                let total = self.sum.map_or(1, |s| s.files.max(1));
                let mut w = Work { title: "Deleting", line: Line::EMPTY.name(self.open.leaf()), percent: 0 };
                let mut gone = 0;
                if self.info.folder {
                    show(&w);
                }
                let done = store::delete(self.files, &self.open, &mut || {
                    gone += 1;
                    w.percent = gone * 100 / total;
                    total == 1 || show(&w)
                });
                self.hold = 0;
                match done {
                    Ok(()) => self.say("Deleted", NOTE_GOOD),
                    Err(e) => self.fail(e),
                }
                self.keep_note(|s| s.read(""));
            }
            Job::Place => {
                let Some(p) = self.placing else { return };
                let to = self.place_it(p, show);
                match to {
                    Ok(to) => {
                        self.placing = None;
                        self.say(if p.copy { "Copied" } else { "Moved" }, NOTE_GOOD);
                        self.keep_note(|s| s.read(to.leaf()));
                    }
                    Err(e) => {
                        self.fail(e);
                        self.keep_note(|s| s.read(""));
                    }
                }
            }
        }
    }

    /// Reading the list again can have something to say, but not over what was just done.
    fn keep_note(&mut self, f: impl FnOnce(&mut Self)) {
        let note = self.note;
        f(self);
        self.note = note;
    }

    fn place_it(&mut self, p: Placing, show: &mut dyn FnMut(&Work) -> bool) -> Result<Path, Stop> {
        let name = p.from.leaf();
        if !p.copy {
            let to = self.folder.with(name)?;
            if to == p.from {
                return Err(Stop::Taken);
            }
            store::move_to(self.files, &p.from, &to)?;
            return Ok(to);
        }
        let mut w = Work { title: "Copying", line: Line::EMPTY.name(name), percent: 0 };
        show(&w);
        let total = store::measure(self.files, &p.from)?.kb.max(1);
        // In KB, so that it fits.
        let (mut kb, mut rest) = (0u32, 0u32);
        self.have = 0;
        store::copy(self.files, &p.from, &self.folder, &mut self.room[..], &mut |bytes| {
            rest += bytes;
            kb += rest / 1024;
            rest %= 1024;
            // Without a product that wouldn't fit, for a big card.
            w.percent = if total < 1 << 24 { kb.min(total) * 100 / total } else { kb / (total / 100) };
            show(&w)
        })
    }

    // ---- each tick ----

    /// Acts on the keys. `show` draws work on the way, and returns false to stop it.
    pub fn tick(&mut self, i: &Input, show: &mut dyn FnMut(&Work) -> bool) -> Want {
        // A note goes after a while, or with the next key.
        self.note_ms = self.note_ms.saturating_add(i.ms);
        let idle = !(i.prev || i.next || i.play || i.back || i.clicks != 0 || i.pressed != 0);
        if self.note_ms > NOTE_MS || !idle {
            self.note = None;
        }
        if let Some(job) = self.job.take() {
            self.work(job, show);
            self.armed = false;
            return Want::Nothing;
        }
        if i.play {
            self.armed = true;
        }
        let want = match self.view {
            View::List => self.tick_list(i),
            View::File => self.tick_file(i),
            View::Reader => self.tick_reader(i),
            View::Rename | View::NewFolder => self.tick_typing(i),
        };
        if i.play_up {
            self.armed = false;
        }
        if self.view == View::List && self.job.is_none() && want == Want::Nothing && idle {
            self.look_up();
        }
        want
    }

    /// The sound couldn't be played.
    pub fn no_sound(&mut self, why: &'static str) {
        self.say(why, NOTE_BAD);
    }

    // ---- what's shown ----

    pub fn model(&self, m: &mut Model) {
        let smk = self.board == 2;
        let play = if smk { "SEQ PLAY" } else { "PLAY" };
        let home = if smk { "SEQ REC" } else { "HOME" };
        let moves = if smk { "<> MOVE  " } else { "-/+ MOVE  " };
        let key = |k: &str, does: &str| Line::of(k).put(" ").put(does);
        (m.title, m.right, m.percent) = (Line::EMPTY, Line::EMPTY, 0);
        m.bar_colour = DIM;
        match self.view {
            View::List => {
                m.page = Page::List;
                self.model_list(m);
                let at = if self.count() == 0 { None } else { Some(self.at(self.marked)) };
                m.bar = match (self.placing, self.folder.is_root()) {
                    (Some(_), true) => key(home, "CANCEL"),
                    (None, true) => key(home, "EXIT"),
                    _ => key(home, "BACK"),
                };
                m.keys = match at {
                    Some(At::Here) => Line::of(moves).put(play).put(if self.job.is_some() { " ..." } else { " HERE" }),
                    Some(At::NewFolder) => Line::of(moves).put(play).put(" NAME IT"),
                    Some(At::Item(_)) if self.placing.is_none() => key(play, if smk { " HOLD OPTIONS" } else { "OPEN  HOLD OPTIONS" }),
                    Some(_) => Line::of(moves).put(play).put(" OPEN"),
                    None => Line::EMPTY,
                };
            }
            View::File => {
                m.page = Page::File;
                self.model_file(m);
                let on = m.buttons[self.button.min(5)];
                (m.button, m.percent) = (self.button, self.hold);
                m.bar = key(home, "BACK");
                m.keys = Line::of(moves);
                if on == "Delete" {
                    m.bar = Line::of("Hold ").put(play).put(" to delete");
                    m.bar_colour = NOTE_BAD;
                    m.keys = m.keys.put(home).put(" BACK");
                } else {
                    // Not "PLAY PLAY".
                    let on = if on == "Play" { "Start" } else { on };
                    let mut upper = [0u8; 8];
                    upper[..on.len()].copy_from_slice(on.as_bytes());
                    upper.make_ascii_uppercase();
                    m.keys = m.keys.put(play).put(" ").bytes(&upper[..on.len()]);
                }
            }
            View::Reader => {
                m.page = Page::Reader;
                m.text[..self.lines].copy_from_slice(&self.rows[..self.lines]);
                m.lines = self.lines;
                let (at, size) = (self.place.at, self.info.size.max(1));
                m.percent = if self.end { 100 } else { (at / (size / 100 + 1)).min(99) };
                m.bar = Line::EMPTY.name(self.open.leaf());
                m.keys = key(play, "OPTIONS  ").put(home).put(" BACK");
            }
            View::Rename | View::NewFolder => {
                m.page = Page::Typing;
                m.title = Line::of(if self.view == View::Rename { "Rename" } else { "New folder" });
                let ending = store::ending(self.open.leaf());
                if self.view == View::Rename && !self.info.folder && !ending.is_empty() {
                    m.right = Line::of(".").name(ending).put(" stays");
                }
                m.name = Line::of(self.typed());
                (m.layer, m.held, m.cursor) = (self.layer, self.held, self.blink < BLINK_MS);
                m.bar = key(play, "SAVE");
                m.keys = key(home, "CANCEL");
            }
        }
        if let Some((note, colour)) = self.note {
            (m.bar, m.bar_colour) = (Line::of(note), colour);
        }
    }

    fn model_list(&self, m: &mut Model) {
        let root = self.folder.is_root();
        m.title = match self.placing {
            Some(p) => Line::of(if p.copy { "Copy to " } else { "Move to " }).name(if root { "the card" } else { self.folder.leaf() }),
            None if root => Line::of("Files"),
            None => Line::EMPTY.name(self.folder.leaf()),
        };
        m.right = match (self.placing.is_some(), root, self.free_kb) {
            (true, ..) => Line::EMPTY,
            (_, true, Some(kb)) => Line::EMPTY.size(kb).put(" free"),
            (_, true, None) => Line::EMPTY,
            _ => Line::EMPTY.many(self.list.count() as u32, "item"),
        };
        m.info = Line::of(if self.open_to() || self.placing.is_none() { "Nothing in here" } else { NO_CHANGES });
        m.rows = [None; LIST_ROWS];
        for (r, row) in m.rows.iter_mut().enumerate() {
            let at = self.top + r;
            if at >= self.count() {
                break;
            }
            *row = Some(match self.at(at) {
                At::Here => {
                    let copy = self.placing.is_some_and(|p| p.copy);
                    let from = self.placing.map_or(Line::EMPTY, |p| Line::EMPTY.name(p.from.leaf()));
                    ListRow { icon: Icon::Here, name: Line::of(if copy { "Copy here" } else { "Move here" }), detail: short(from) }
                }
                At::NewFolder => ListRow { icon: Icon::New, name: Line::of("New folder"), detail: Line::EMPTY },
                At::Item(n) => {
                    let item = self.list.item(n);
                    let detail = match (item.kind, item.detail) {
                        (Kind::Folder | Kind::Sound, UNKNOWN) => Line::EMPTY,
                        (Kind::Folder, 999..) => Line::of("999+ items"),
                        (Kind::Folder, n) => Line::EMPTY.many(n, "item"),
                        (Kind::Sound, s) if s != 0 => Line::EMPTY.time(s),
                        _ => Line::EMPTY.size(item.size.div_ceil(1024)),
                    };
                    ListRow { icon: Icon::Of(item.kind), name: Line::EMPTY.name(self.list.name(n)), detail }
                }
            });
        }
        m.marked = self.marked - self.top;
        (m.up, m.down) = (self.top > 0, self.top + LIST_ROWS < self.count());
    }

    fn model_file(&self, m: &mut Model) {
        m.kind = self.kind;
        m.title = Line::of(match self.kind {
            Kind::Folder => "Folder",
            Kind::Sound => "Sound",
            Kind::Song => "Song",
            Kind::Text => "Text",
            Kind::Other => "File",
        });
        m.name = Line::EMPTY.name(self.open.leaf());
        m.right = if self.info.folder { Line::EMPTY } else { Line::EMPTY.size(self.info.size.div_ceil(1024)) };
        m.buttons = self.buttons();
        m.why = if self.open.kept() { Line::of(NO_CHANGES) } else { Line::EMPTY };
        m.peaks = self.wave.map(|_| self.peaks);
        let s = &self.sounding;
        m.played = if s.on { s.played } else { 0 };
        (m.info, m.info2) = (date(&self.info), Line::EMPTY);
        match (self.kind, self.wave) {
            (Kind::Sound, Some(w)) => {
                m.info = Line::EMPTY.time(if s.on { s.seconds } else { 0 }).put(" / ").time(w.seconds());
                let channels = match w.channels {
                    1 => " kHz mono",
                    2 => " kHz stereo",
                    _ => " kHz",
                };
                m.info2 = Line::EMPTY.number(w.rate / 1000).put(".").number(w.rate % 1000 / 100).put(channels);
            }
            (Kind::Song, _) if s.on => {
                m.info = Line::EMPTY.time(s.seconds).put(" / ").time(s.total);
                m.info2 = Line::EMPTY.number(s.kbps).put(" kbps");
            }
            (Kind::Folder, _) => {
                if let Some(sum) = self.sum {
                    m.info = Line::EMPTY.many(sum.files, "file");
                    m.info2 = Line::EMPTY.size(sum.kb);
                } else {
                    m.info = Line::of("Counting...");
                }
            }
            _ => {}
        }
    }
}

/// Said where /MBOOT leaves something out.
const NO_CHANGES: &str = "Changes are not allowed in /MBOOT";

/// A name cut to go beside something.
fn short(l: Line) -> Line {
    let mut room = [0u8; 64];
    Line::EMPTY.bytes(kit::canvas::fit(kit::canvas::Face::Small, l.text(), 96, &mut room))
}

/// "27 Dec 2026, 17:46", or nothing if the card doesn't say.
fn date(i: &Info) -> Line {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (d, t) = (u32::from(i.date), u32::from(i.time));
    let Some(month) = MONTHS.get((d >> 5 & 15).wrapping_sub(1) as usize) else { return Line::EMPTY };
    let l = Line::EMPTY.number(d & 31).put(" ").put(month).put(" ").number(1980 + (d >> 9));
    l.put(", ").two(t >> 11).put(":").two(t >> 5 & 63)
}

