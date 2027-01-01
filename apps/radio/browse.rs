// SPDX-License-Identifier: MIT
//! What Radio does with the keys: the first list, those of stations, countries and genres, typing what to look for, and
//! the station on. It touches no hardware, so tests/radio_host.rs works it by its keys.
use crate::favorites::{self, Favorites};
use crate::http::Text;
use crate::list::{ADDRESS, ASKED, Item, List, Reads};
use crate::look::{Icon, LIST_ROWS, ListRow, Model, Page, Tone};
use crate::words::Line;
use kit::canvas::{DIM, RED};
use kit::fat::files::{Fail, Files};
use kit::textentry;

/// How long PLAY is held to make a station a favorite, or not one.
const HOLD_MS: u32 = 600;
const NOTE_MS: u32 = 4000;
/// How long a station plays to be one of those heard.
const HEARD_MS: u32 = 10_000;
pub const TYPED: usize = 30;

/// What the keys did since the last tick.
#[derive(Clone, Copy, Default)]
pub struct Input {
    pub ms: u32,
    /// OCT- and OCT+, or < and >: pressed, or held for a while. SELECT: its clicks, clockwise positive.
    pub prev: bool,
    pub next: bool,
    pub clicks: i32,
    pub back: bool,
    /// PLAY went down, came up, and how long it's been down.
    pub play: bool,
    pub play_up: bool,
    pub play_ms: u32,
    pub record: bool,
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
    /// Ask radio-browser.info for request(), into the list; loaded() when it's there.
    Ask(Reads),
    /// The favorites into the list; loaded() then.
    Favorites,
    /// Those heard last into the list; loaded() then. And `now` to be the first of them.
    Recent,
    Heard,
    /// Play `now`, from the start; or stop.
    Listen,
    Stop,
    /// Make chosen() a favorite, or no longer one; faved() then.
    Favorite(bool),
    Record,
    /// Stop recording, and keep it.
    Keep,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Home,
    List,
    Typing,
    Player,
}

/// What a list has.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Source {
    Favorites,
    Recent,
    Popular,
    Countries,
    Genres,
    /// Of the one with this code, or this tag.
    Country([u8; 2]),
    Genre(u8),
    Search,
}

/// Genres as they're shown, and the tag where it's another.
const GENRES: [(&str, &str); 36] = [
    ("60s", "1960s"), ("70s", "1970s"), ("80s", "1980s"), ("90s", "1990s"), ("Alternative", ""), ("Ambient", ""),
    ("Blues", ""), ("Chillout", ""), ("Christian", ""), ("Classic rock", ""), ("Classical", ""), ("Country", ""),
    ("Dance", ""), ("Disco", ""), ("Drum and bass", ""), ("Electronic", ""), ("Folk", ""), ("Funk", ""), ("Hip hop", ""),
    ("House", ""), ("Indie", ""), ("Jazz", ""), ("Latin", ""), ("Lounge", ""), ("Metal", ""), ("News", ""), ("Oldies", ""),
    ("Pop", ""), ("Reggae", ""), ("RnB", ""), ("Rock", ""), ("Soul", ""), ("Sports", ""), ("Talk", ""), ("Techno", ""),
    ("Trance", ""),
];

/// The station that's on, or was last.
pub struct Now {
    pub url: Text<ADDRESS>,
    pub name: Line,
    place: Line,
    /// Its place in the list, while that's the one it was chosen from.
    at: Option<usize>,
    /// How long it's been heard.
    ms: u32,
}

/// How the station does, from the app.
#[derive(Clone, Copy)]
pub struct Status<'a> {
    /// Not stopped.
    pub on: bool,
    /// Heard now.
    pub playing: bool,
    pub words: &'static str,
    pub bad: bool,
    pub title: &'a [u8],
    pub kbps: u32,
    /// For how many seconds it's been recorded.
    pub recording: Option<u32>,
}

pub struct Browser<'a> {
    pub list: &'a mut List,
    pub favorites: &'a mut Favorites,
    pub now: Option<Now>,
    place: Place,
    source: Source,
    /// Where in each list the mark is, and the first row shown.
    home: usize,
    marked: usize,
    top: usize,
    /// The place in the countries or genres to come back to.
    group: usize,
    loading: bool,
    error: &'static str,
    /// The first of the stations asked for, in the whole list.
    from: u32,
    typed: [u8; TYPED + 1],
    blink: u32,
    layer: u32,
    held: u32,
    /// PLAY went down here and hasn't done anything yet.
    armed: bool,
    note: Line,
    note_ms: u32,
    smk: bool,
}

const SECTIONS: [(&str, Icon); 6] = [
    ("Favorites", Icon::Heart), ("Recent", Icon::Clock), ("Popular", Icon::Popular), ("Countries", Icon::Globe),
    ("Genres", Icon::Genre), ("Search", Icon::Find),
];

impl<'a> Browser<'a> {
    pub fn new(list: &'a mut List, favorites: &'a mut Favorites, smk: bool) -> Browser<'a> {
        Browser {
            list, favorites, now: None, place: Place::Home, source: Source::Favorites, home: 0, marked: 0, top: 0, group: 0,
            loading: false, error: "", from: 0, typed: [0; TYPED + 1], blink: 0, layer: 0, held: 0, armed: false,
            note: Line::EMPTY, note_ms: 0, smk,
        }
    }

    pub fn typing(&self) -> bool {
        self.place == Place::Typing
    }

    /// A list of stations, not of what they're sorted by.
    fn stations(&self) -> bool {
        !matches!(self.source, Source::Countries | Source::Genres)
    }

    fn rows(&self) -> usize {
        match self.place {
            Place::Home => SECTIONS.len() + usize::from(self.now.is_some()),
            _ if self.loading => 0,
            _ => self.list.count + usize::from(self.list.more.is_some()),
        }
    }

    /// The station that's meant: its address and name.
    pub fn chosen(&self) -> Option<(&[u8], &[u8])> {
        if self.place == Place::Player {
            return self.now.as_ref().map(|n| (n.url.bytes(), n.name.text()));
        }
        self.list.get(self.marked).map(|i| (i.url, i.name))
    }

    pub fn say(&mut self, note: Line) {
        (self.note, self.note_ms) = (note, NOTE_MS);
    }

    // ---- getting a list ----

    fn open(&mut self, source: Source, marked: usize) -> Want {
        (self.place, self.source, self.from, self.note_ms) = (Place::List, source, 0, 0);
        self.get(marked)
    }

    fn get(&mut self, marked: usize) -> Want {
        // What's in the list changes, so the station on has no place in it.
        if let Some(n) = &mut self.now {
            n.at = None;
        }
        // PLAY, which asked for it, doesn't play a station of it when it comes up.
        self.armed = false;
        (self.marked, self.top, self.error, self.loading) = (marked, 0, "", true);
        match self.source {
            Source::Favorites => Want::Favorites,
            Source::Recent => Want::Recent,
            Source::Genres => {
                self.list.clear();
                for (name, _) in GENRES {
                    self.list.add(&Item { name: name.as_bytes(), url: b"", place: b"", kbps: 0 });
                }
                self.loading = false;
                Want::Nothing
            }
            Source::Countries => Want::Ask(Reads::Countries),
            _ => Want::Ask(Reads::Stations),
        }
    }

    /// The path that gets the list from radio-browser.info.
    pub fn request(&self, to: &mut Text<200>) {
        fn number(to: &mut Text<200>, key: &str, v: u32) {
            to.add(key.as_bytes());
            to.add(Line::EMPTY.number(v).text());
        }
        to.clear();
        if self.source == Source::Countries {
            to.add(b"/json/countries?hidebroken=true");
            return;
        }
        to.add(b"/json/stations/search?codec=MP3&hidebroken=true&order=clickcount&reverse=true");
        number(to, "&limit=", ASKED);
        number(to, "&offset=", self.from);
        let (key, value) = match &self.source {
            Source::Country(code) => ("&countrycode=", &code[..]),
            Source::Genre(g) => {
                let (name, tag) = GENRES[usize::from(*g)];
                ("&tag=", if tag.is_empty() { name } else { tag }.as_bytes())
            }
            Source::Search => ("&name=", kit::fat::until_zero(&self.typed)),
            _ => return,
        };
        to.add(key.as_bytes());
        // The directory tells capitals apart in tags, and has them in small letters.
        let tag = matches!(self.source, Source::Genre(_));
        for &c in value {
            let c = if tag { c.to_ascii_lowercase() } else { c };
            if c.is_ascii_alphanumeric() {
                to.add(&[c]);
            } else {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                to.add(&[b'%', HEX[usize::from(c >> 4)], HEX[usize::from(c & 15)]]);
            }
        }
    }

    /// The list is there, or why not.
    pub fn loaded(&mut self, r: Result<(), &'static str>) {
        self.loading = false;
        if let Err(e) = r {
            self.list.clear();
            self.error = e;
        }
        self.marked = self.marked.min(self.rows().saturating_sub(1));
        self.follow();
    }

    /// The first of the stations asked for, in the whole list.
    pub fn from(&self) -> u32 {
        self.from
    }

    /// Puts chosen() in the file, or takes it out.
    pub fn favorite_on(&mut self, files: &mut Files, add: bool) -> Result<(), Fail> {
        let (mut url, mut name) = (Text::<ADDRESS>::new(), Line::EMPTY);
        if let Some((u, n)) = self.chosen() {
            url.set(u);
            name = name.bytes(n);
        }
        if add { self.favorites.add(files, url.bytes(), name.text()) } else { self.favorites.remove(files, url.bytes()) }
    }

    /// Puts `now` before the others heard.
    pub fn was_heard(&self, files: &mut Files) -> Result<(), Fail> {
        self.now.as_ref().map_or(Ok(()), |n| favorites::heard(files, n.url.bytes(), n.name.text()))
    }

    /// Whether a list is waited for.
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// A favorite was made or taken away, or why not.
    pub fn faved(&mut self, added: bool, r: Result<(), &'static str>) -> Want {
        self.say(Line::of(match r {
            Err(e) => e,
            Ok(()) if added => "Added to favorites",
            Ok(()) => "Removed from favorites",
        }));
        // What's shown of them changes.
        if r.is_ok() && self.source == Source::Favorites && !self.loading {
            let (place, at) = (self.place, self.now.as_ref().and_then(|n| n.at));
            if place == Place::List || at.is_some() {
                let marked = self.marked;
                let want = self.get(marked);
                self.place = place;
                return want;
            }
        }
        Want::Nothing
    }

    // ---- the keys ----

    fn follow(&mut self) {
        let marked = self.marked_now();
        self.top = self.top.clamp((marked + 1).saturating_sub(LIST_ROWS), marked);
    }

    /// The mark, moved.
    fn moved(&mut self, i: &Input) {
        let last = self.rows().saturating_sub(1);
        let by = i.clicks + i32::from(i.next) - i32::from(i.prev);
        let marked = if self.place == Place::Home { &mut self.home } else { &mut self.marked };
        *marked = marked.saturating_add_signed(by as isize).min(last);
        self.follow();
    }

    fn go_home(&mut self) {
        (self.place, self.top, self.loading) = (Place::Home, 0, false);
        self.follow();
    }

    /// Plays the station at this place of the list.
    fn listen(&mut self, at: usize) -> Want {
        let Some(i) = self.list.get(at) else { return Want::Nothing };
        let mut url = Text::new();
        url.set(i.url);
        let now = Now { url, name: Line::EMPTY.bytes(i.name), place: Line::EMPTY.bytes(i.place), at: Some(at), ms: 0 };
        if self.now.is_none() {
            self.home += 1;
        }
        self.now = Some(now);
        (self.marked, self.place, self.note_ms) = (at, Place::Player, 0);
        self.follow();
        Want::Listen
    }

    /// Whether PLAY has been held long enough, once a press.
    fn held(&mut self, i: &Input) -> bool {
        let held = self.armed && i.play_ms >= HOLD_MS;
        self.armed &= !held;
        held
    }

    fn favorite(&self) -> Want {
        self.chosen().map_or(Want::Nothing, |(url, _)| Want::Favorite(!self.favorites.has(url)))
    }

    pub fn tick(&mut self, i: &Input, s: &Status) -> Want {
        self.note_ms = self.note_ms.saturating_sub(i.ms);
        self.blink = (self.blink + i.ms) % 1000;
        (self.layer, self.held) = (i.layer, i.held);
        if i.play {
            self.armed = true;
        }
        let up = i.play_up && self.armed;
        if i.play_up {
            self.armed = false;
        }
        let want = match self.place {
            Place::Home => self.tick_home(i),
            Place::List => self.tick_list(i, up),
            Place::Typing => self.tick_typing(i),
            Place::Player => self.tick_player(i, up, s),
        };
        // A recording has the card to itself.
        if want == Want::Nothing && s.playing && s.recording.is_none()
            && let Some(n) = &mut self.now
            && n.ms < HEARD_MS
        {
            n.ms += i.ms;
            if n.ms >= HEARD_MS {
                return Want::Heard;
            }
        }
        want
    }

    fn tick_home(&mut self, i: &Input) -> Want {
        self.moved(i);
        if i.back {
            return Want::Leave;
        }
        if !i.play {
            return Want::Nothing;
        }
        self.armed = false;
        let first = usize::from(self.now.is_some());
        match self.home.checked_sub(first) {
            None => {
                self.place = Place::Player;
                Want::Nothing
            }
            Some(0) => self.open(Source::Favorites, 0),
            Some(1) => self.open(Source::Recent, 0),
            Some(2) => self.open(Source::Popular, 0),
            Some(3) => self.open(Source::Countries, 0),
            Some(4) => self.open(Source::Genres, 0),
            _ => {
                self.place = Place::Typing;
                Want::Nothing
            }
        }
    }

    fn tick_list(&mut self, i: &Input, up: bool) -> Want {
        if i.back {
            return match self.source {
                Source::Country(_) => self.open(Source::Countries, self.group),
                Source::Genre(_) => {
                    let want = self.open(Source::Genres, self.group);
                    self.follow();
                    want
                }
                Source::Search => {
                    self.loading = false;
                    self.place = Place::Typing;
                    Want::Nothing
                }
                _ => {
                    self.go_home();
                    Want::Nothing
                }
            };
        }
        self.moved(i);
        if self.rows() == 0 {
            // Tried again.
            return if i.play && !self.error.is_empty() { self.get(self.marked) } else { Want::Nothing };
        }
        if self.marked == self.list.count {
            if i.play {
                self.armed = false;
                self.from = self.list.more.unwrap_or(0);
                return self.get(0);
            }
            return Want::Nothing;
        }
        if !self.stations() {
            if !i.play {
                return Want::Nothing;
            }
            self.armed = false;
            self.group = self.marked;
            let source = if self.source == Source::Genres {
                Source::Genre(self.marked as u8)
            } else {
                let code = self.list.get(self.marked).and_then(|c| c.url.try_into().ok());
                code.map_or(Source::Popular, Source::Country)
            };
            return self.open(source, 0);
        }
        if self.held(i) {
            self.favorite()
        } else if up {
            self.listen(self.marked)
        } else {
            Want::Nothing
        }
    }

    fn tick_typing(&mut self, i: &Input) -> Want {
        if i.back {
            self.go_home();
            return Want::Nothing;
        }
        if textentry::type_keys(&mut self.typed, TYPED, i.pressed, i.layer) {
            self.blink = 0;
        }
        if i.play && !self.words().trim_ascii().is_empty() {
            self.armed = false;
            return self.open(Source::Search, 0);
        }
        Want::Nothing
    }

    fn words(&self) -> &[u8] {
        kit::fat::until_zero(&self.typed)
    }

    fn tick_player(&mut self, i: &Input, up: bool, s: &Status) -> Want {
        if s.recording.is_some() {
            // Nothing that would end the station in the middle of it.
            self.armed = false;
            return if i.record || i.back { Want::Keep } else { Want::Nothing };
        }
        if i.back {
            // To the list it's from, if that's the one there.
            if self.now.as_ref().is_some_and(|n| n.at.is_some()) {
                self.place = Place::List;
                self.follow();
            } else {
                self.go_home();
            }
            return Want::Nothing;
        }
        if i.record && s.playing {
            return Want::Record;
        }
        if self.held(i) {
            return self.favorite();
        }
        if up {
            return if s.on { Want::Stop } else { Want::Listen };
        }
        let by = i.clicks.signum() + i32::from(i.next) - i32::from(i.prev);
        if by != 0
            && !self.loading
            && let Some(at) = self.now.as_ref().and_then(|n| n.at)
        {
            let to = at.saturating_add_signed(by.signum() as isize);
            if to != at && to < self.list.count {
                return self.listen(to);
            }
        }
        Want::Nothing
    }

    // ---- the screen ----

    pub fn model(&self, m: &mut Model, s: &Status) {
        let home = if self.smk { "SEQ REC" } else { "HOME" };
        let moves = if self.smk { "< > MOVE" } else { "OCT MOVE" };
        let key = |what: &str| Line::of(home).put(" ").put(what);
        (m.right, m.bar_colour) = (Line::EMPTY, DIM);
        match self.place {
            Place::Home => {
                m.page = Page::List;
                m.title = Line::of("Radio");
                m.bar = Line::of("PLAY OPEN  ").put(key("EXIT").as_str());
                m.keys = Line::of(moves);
            }
            Place::List => {
                m.page = Page::List;
                m.title = match self.source {
                    Source::Favorites => Line::of("Favorites"),
                    Source::Recent => Line::of("Recent"),
                    Source::Popular => Line::of("Popular"),
                    Source::Countries => Line::of("Countries"),
                    Source::Genres => Line::of("Genres"),
                    Source::Country(_) | Source::Genre(_) => self.group_name(),
                    Source::Search => Line::EMPTY.bytes(self.words()),
                };
                (m.name, m.info) = if self.loading {
                    (Line::of("Getting the list..."), Line::EMPTY)
                } else if !self.error.is_empty() {
                    (Line::of(self.error), Line::of("Press PLAY to try again."))
                } else if self.source == Source::Favorites {
                    (Line::of("No favorites yet."), Line::of("Hold PLAY on a station to add it."))
                } else if self.source == Source::Recent {
                    (Line::of("Nothing yet."), Line::of("Stations you play show here."))
                } else {
                    (Line::of("No stations found."), Line::EMPTY)
                };
                if self.rows() != 0 {
                    let first = if self.stations() { self.from } else { 0 };
                    if self.marked < self.list.count {
                        m.right = Line::EMPTY.number(first + self.marked as u32 + 1);
                        if self.list.more.is_none() {
                            m.right = m.right.put(" of ").number(first + self.list.count as u32);
                        }
                    }
                }
                let station = self.stations() && self.marked < self.list.count;
                let (play, more) = match (self.rows() != 0, station) {
                    (true, true) => ("PLAY LISTEN  ", "HOLD PLAY FAVORITE"),
                    (true, false) => ("PLAY OPEN  ", moves),
                    (false, _) if self.error.is_empty() => ("", ""),
                    (false, _) => ("PLAY RETRY  ", ""),
                };
                m.bar = Line::of(play).put(key("BACK").as_str());
                m.keys = if self.note_ms != 0 { self.note } else { Line::of(more) };
            }
            Place::Typing => {
                m.page = Page::Typing;
                m.title = Line::of("Search");
                m.name = Line::EMPTY.bytes(self.words());
                (m.layer, m.held, m.cursor) = (self.layer, self.held, self.blink < 500);
                m.hint = Line::of(if self.smk { "Hold < for ABC, > for 123" } else { "Hold OCT- for ABC, OCT+ for 123" });
                m.bar = Line::of("PLAY SEARCH");
                m.keys = key("CANCEL");
            }
            Place::Player => self.player(m, s, home),
        }
        if m.page == Page::List {
            let rows = self.rows();
            m.marked = self.marked_now() - self.top.min(self.marked_now());
            for (i, row) in m.rows.iter_mut().enumerate() {
                *row = (self.top + i < rows).then(|| self.row(self.top + i, s));
            }
            (m.up, m.down) = (self.top != 0 && rows != 0, self.top + LIST_ROWS < rows);
        }
    }

    fn marked_now(&self) -> usize {
        if self.place == Place::Home { self.home } else { self.marked }
    }

    fn group_name(&self) -> Line {
        match self.source {
            Source::Genre(g) => Line::of(GENRES[usize::from(g)].0),
            Source::Country(c) => self.list.get(0).filter(|i| !i.place.is_empty() && !self.loading)
                .map_or(Line::EMPTY.bytes(&c), |i| Line::EMPTY.bytes(i.place)),
            _ => Line::EMPTY,
        }
    }

    fn row(&self, i: usize, s: &Status) -> ListRow {
        let plain = ListRow { icon: Icon::More, name: Line::EMPTY, detail: Line::EMPTY, favorite: false };
        if self.place == Place::Home {
            let first = usize::from(self.now.is_some());
            let Some(k) = i.checked_sub(first) else {
                let name = self.now.as_ref().map_or(Line::EMPTY, |n| n.name);
                let words = if s.recording.is_some() { "Recording" } else if s.playing { "Playing" } else if s.on { "" } else { "Stopped" };
                return ListRow { icon: if s.on { Icon::Playing } else { Icon::Station }, name, detail: Line::of(words), ..plain };
            };
            let (name, icon) = SECTIONS[k];
            let n = self.favorites.count as u32;
            let detail = if k == 0 && n != 0 { Line::EMPTY.number(n) } else { Line::EMPTY };
            return ListRow { icon, name: Line::of(name), detail, ..plain };
        }
        let Some(item) = self.list.get(i) else { return ListRow { name: Line::of("More stations"), ..plain } };
        let name = Line::EMPTY.bytes(item.name);
        if !self.stations() {
            let icon = if self.source == Source::Genres { Icon::Genre } else { Icon::Globe };
            return ListRow { icon, name, ..plain };
        }
        let on = s.on && self.now.as_ref().is_some_and(|n| n.url.bytes() == item.url);
        ListRow {
            icon: if on { Icon::Playing } else { Icon::Station },
            name,
            detail: if item.kbps == 0 { Line::EMPTY } else { Line::EMPTY.number(item.kbps).put("k") },
            favorite: self.favorites.has(item.url),
        }
    }

    fn player(&self, m: &mut Model, s: &Status, home: &str) {
        m.page = Page::Player;
        m.title = Line::of("Radio");
        let Some(now) = &self.now else { return };
        if let Some(at) = now.at {
            m.right = Line::EMPTY.number(self.from + at as u32 + 1);
            if self.list.more.is_none() {
                m.right = m.right.put(" of ").number(self.from + self.list.count as u32);
            }
        }
        (m.name, m.favorite) = (now.name, self.favorites.has(now.url.bytes()));
        m.info = now.place;
        if s.kbps != 0 {
            m.info = if m.info.is_empty() { m.info } else { m.info.put("   ") }.number(s.kbps).put(" kbps");
        }
        // Most write "Artist - Song".
        let cut = s.title.windows(3).position(|w| w == b" - ");
        let (artist, song) = cut.map_or((&b""[..], s.title), |i| (&s.title[..i], &s.title[i + 3..]));
        (m.song, m.artist) = if s.on { (Line::theirs(song), Line::theirs(artist)) } else { (Line::EMPTY, Line::EMPTY) };
        if m.song.is_empty() {
            (m.song, m.artist) = (m.artist, Line::EMPTY);
        }
        // A title in another alphabet has nothing to read here.
        if !m.song.readable() && !m.song.is_empty() && !m.artist.readable() {
            (m.song, m.artist) = (Line::EMPTY, Line::EMPTY);
        }
        let rec = if self.smk { "FX" } else { "REC" };
        let turn = if self.smk { "< > STATION  " } else { "OCT STATION  " };
        if let Some(seconds) = s.recording {
            (m.state, m.tone) = (Line::of("Recording ").time(seconds), Tone::Recording);
            m.hint = Line::of(rec).put(" to stop");
            (m.bar, m.keys) = (Line::of(rec).put(" STOP"), Line::of("SAVES TO /samples"));
            m.bar_colour = RED;
            return;
        }
        m.state = Line::of(s.words);
        m.tone = match (s.on, s.playing, s.bad) {
            (false, ..) => Tone::Quiet,
            (_, true, _) => Tone::Playing,
            (_, _, true) => Tone::Bad,
            _ => Tone::Busy,
        };
        m.hint = if s.bad { Line::EMPTY } else { Line::of("Hold PLAY: favorite") };
        if self.note_ms != 0 {
            (m.state, m.hint) = (self.note, Line::EMPTY);
        }
        m.bar = Line::of(if s.on { "PLAY STOP" } else { "PLAY LISTEN" });
        if s.playing {
            m.bar = m.bar.put("  ").put(rec).put(" SAMPLE");
        }
        m.keys = if now.at.is_some() { Line::of(turn) } else { Line::EMPTY }.put(home).put(" BACK");
    }

    /// Whether SELECT and OCT- and OCT+ do something now, and PLAY, and REC.
    pub fn usable(&self, s: &Status) -> (bool, bool, bool) {
        let quiet = s.recording.is_none();
        match self.place {
            Place::Home => (true, true, false),
            Place::List => (self.rows() > 1, self.rows() != 0 || !self.error.is_empty(), false),
            Place::Typing => (false, !self.words().trim_ascii().is_empty(), false),
            Place::Player => (quiet && self.now.as_ref().is_some_and(|n| n.at.is_some()), quiet, s.playing || !quiet),
        }
    }
}
