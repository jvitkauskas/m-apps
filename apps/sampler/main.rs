// SPDX-License-Identifier: MIT
//! Records what a computer or a phone plays over USB, where it's a speaker, onto the card.
//!
//! REC starts and stops. Then knobs 1 to 4 set the start, the end, the zoom and stereo or mono, SEL normalizes it,
//! PLAY plays it, SAVE asks for a name, /samples/SMPnnn.WAV if none is typed, and REC records over it. HOME throws it
//! away, and leaves once there's nothing to throw away. The lowest key plays from the start, and the highest the last
//! second, to hear the end by; SEQ turns looping on and off. The buttons that do something are lit. On the SMK-37, FX is SEL, < is HOME and > is SAVE.
//!
//! A firmware can open it (call.rs): then SAVE, or leaving, goes back there.
//!
//! USB's packets, the speaker and the panel are the tick's (engine.rs). Here the card and the screen, which share SPI1,
//! take turns, and may be late by up to the ring's 0.7 s.
#![no_std]
#![cfg_attr(target_arch = "pi32v2", feature(optimize_attribute))]
mod call;
mod engine;
mod fonts;
mod look;
#[cfg(sampler_test)]
mod selftest;
mod store;
mod take;

use call::Call;
use kit::board::{board_init, board_restore};
use kit::canvas::Hooks;
use kit::fat::files::Fail;
use kit::platform::{hal_delay_us, hal_reset};
use kit::{Global, app, card, keys, log, panel, pot, textentry};
use look::{Look, Model, State, Strip};
use store::{LONGEST, Name, Store};
use take::{Detail, Edit, FRAME, Overview, Playing, View};

/// The most the screen is sent at a time while the card is waiting.
const SCREEN_BYTES: u32 = 4096;
/// The card's reads for playing, before the screen has its turn.
const MOST_READS: u32 = 16;
const LOOK_EVERY_MS: u32 = 40;
/// While editing nothing comes in, so what the knobs change is drawn at once, and whole.
const EDIT_EVERY_MS: u32 = 15;
/// Written to the card at a time while recording: 8 to 32 KB.
const LEAST: u32 = 2048;
const MOST: u32 = 8192;

// What's big, all zeros, so none of it is in the file.
static STORE: Global<Store> = Global::new(Store::new());
static OVERVIEW: Global<Overview> = Global::new(Overview::new());
static STRIP: Global<Strip> = Global::new(Strip::new());

kit::app!(main);

/// The card steps off the bus it shares with the screen.
struct CardOff {
    lsb_mhz: u32,
    open: bool,
    #[cfg(sampler_test)]
    times: selftest::Times,
}

impl Hooks for CardOff {
    fn before(&mut self) {
        #[cfg(sampler_test)]
        self.times.sending();
        if self.open {
            card::close();
        }
    }

    fn after(&mut self) {
        if self.open {
            card::open(self.lsb_mhz);
            card::fast(self.lsb_mhz);
        }
        #[cfg(sampler_test)]
        self.times.sent();
    }
}

fn why(e: Fail) -> &'static str {
    match e {
        Fail::Full => "The card is full",
        Fail::Card(e) => e,
        Fail::Exists => "That name is taken",
        Fail::Denied => "A file is read-only",
        _ => "Can't use the samples folder",
    }
}

struct Screen {
    strip: &'static mut Strip,
    look: Look,
    card: CardOff,
    at: u32,
    level: u32,
}

impl Screen {
    /// Draws, if it's time.
    fn show(&mut self, m: &mut Model) {
        let now = engine::ms();
        let edit = matches!(m.state, State::Edit | State::Naming);
        if now.wrapping_sub(self.at) < if edit { EDIT_EVERY_MS } else { LOOK_EVERY_MS } {
            return;
        }
        self.at = now;
        // Up at once, and down slowly.
        self.level = engine::peak().max(self.level - self.level / 4);
        if self.level < 64 {
            self.level = 0;
        }
        m.level = self.level;
        self.strip.budget(if edit { 0 } else { SCREEN_BYTES });
        #[cfg(sampler_test)]
        let began = selftest::clock();
        self.look.update(self.strip, m, &mut self.card);
        #[cfg(sampler_test)]
        self.card.times.picture(began);
    }

    /// Draws all of it now.
    fn all(&mut self, m: &Model) {
        self.strip.budget(0);
        self.look.update(self.strip, m, &mut self.card);
        self.strip.budget(SCREEN_BYTES);
    }
}

fn model<'a>(
    state: State,
    overview: &'a Overview,
    (edit, view, detail): (&Edit, &View, &'a Detail),
    (playing, looping): (Option<Playing>, bool),
    (saved, naming, call): (&'a Option<Name>, &'a Naming, &'a Option<Call>),
    room: u32,
    warning: &'static str,
) -> Model<'a> {
    Model {
        smk: panel::smk(),
        state,
        connected: engine::connected(),
        streaming: engine::streaming(),
        level: 0,
        overview,
        edit: *edit,
        view: *view,
        detail,
        playing: playing.map(|p| p.heard(edit, engine::waiting())),
        looping,
        percent: 0,
        room,
        saved: saved.as_ref().map_or(&[], Name::bytes),
        called: call.is_some(),
        tag: call.as_ref().map_or(&[], Call::tag),
        page: call.as_ref().map_or(&[], Call::page),
        purpose: call.as_ref().map_or(&[], Call::purpose),
        name: naming.text(),
        given: naming.given,
        piano: if state == State::Naming { (layer(), panel::piano(panel::held())) } else { (0, 0) },
        warning,
    }
}

/// The name being typed.
struct Naming {
    /// It ends in a zero.
    text: [u8; LONGEST + 1],
    /// Still the one it was given, which what's typed takes the place of.
    given: bool,
}

impl Naming {
    const fn new() -> Naming {
        Naming { text: [0; LONGEST + 1], given: true }
    }

    fn give(&mut self, name: &Name) {
        *self = Naming::new();
        self.text[..name.stem().len()].copy_from_slice(name.stem());
    }

    fn text(&self) -> &[u8] {
        &self.text[..self.text.iter().position(|&c| c == 0).unwrap_or(LONGEST)]
    }

    /// The piano keys pressed, F3 the lowest bit: whether it changed. Deleting goes on from the name it was given.
    fn keys(&mut self, pressed: u32, layer: u32) -> bool {
        let deletes = (0..keys::PIANO).any(|k| pressed >> k & 1 != 0 && textentry::char_for(k, layer) == 0);
        let types = (0..keys::PIANO).any(|k| pressed >> k & 1 != 0 && textentry::char_for(k, layer) > textentry::NOTHING);
        if self.given && types && !deletes {
            self.text = [0; LONGEST + 1];
        }
        let changed = textentry::type_keys(&mut self.text, LONGEST, pressed, layer) || self.given && types;
        self.given &= !changed;
        changed
    }
}

/// What the piano types now.
fn layer() -> u32 {
    let held = panel::held();
    let down = |button: u64, key: u32| if held & button != 0 { key } else { 0 };
    textentry::layer(down(panel::OCT_DOWN, keys::OCT_DOWN) | down(panel::OCT_UP, keys::OCT_UP))
}

struct Sampler {
    store: &'static mut Store,
    overview: &'static mut Overview,
    screen: Screen,
    state: State,
    edit: Edit,
    view: View,
    detail: Detail,
    /// The most frames there's room for.
    room: u32,
    playing: Option<Playing>,
    /// When each knob was last turned.
    turned: [u32; panel::KNOBS],
    looping: bool,
    saved: Option<Name>,
    naming: Naming,
    /// The firmware that opened the sampler, if one did.
    call: Option<Call>,
    warning: &'static str,
}

impl Sampler {
    /// Draws, if it's time, or all of it now.
    fn show(&mut self, now: bool) {
        let mut m = model(
            self.state,
            self.overview,
            (&self.edit, &self.view, &self.detail),
            (self.playing, self.looping),
            (&self.saved, &self.naming, &self.call),
            self.room,
            self.warning,
        );
        if now {
            self.screen.all(&m);
        } else {
            self.screen.show(&mut m);
        }
    }

    /// Nothing recorded, and hearing what comes in.
    fn ready(&mut self) -> Result<(), Fail> {
        self.playing = None;
        self.overview.clear();
        self.room = self.store.ready()?;
        engine::listen();
        self.state = State::Ready;
        Ok(())
    }

    fn record(&mut self) -> Result<(), Fail> {
        if self.room < take::RATE {
            return Err(Fail::Full);
        }
        (self.saved, self.warning) = (None, "");
        self.store.begin()?;
        engine::record();
        self.state = State::Recording;
        Ok(())
    }

    /// Takes what's in the ring to the card, if `least` frames wait: whether there was any.
    fn take(&mut self, least: u32) -> Result<bool, Fail> {
        let frames = engine::recorded(least, MOST.min(self.room - self.overview.frames));
        // Whole sectors go straight from the ring; the rest waits, unless it's the last.
        let n = if least > 1 { frames.len() & !127 } else { frames.len() };
        if n == 0 {
            return Ok(false);
        }
        self.store.append(self.overview.frames, &frames[..n])?;
        self.overview.add(&frames[..n]);
        engine::taken(n as u32);
        Ok(true)
    }

    /// The last of the recording, and on to editing it.
    fn recorded(&mut self, mut failed: Option<Fail>) -> Result<(), Fail> {
        engine::hold();
        while failed.is_none() {
            match self.take(1) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => failed = Some(e),
            }
        }
        self.store.recorded()?;
        engine::play();
        log!("recorded ", self.overview.frames, " frames, lost ", engine::lost());
        if self.overview.frames == 0 {
            self.warning = failed.map_or("Nothing was playing", why);
            return self.ready();
        }
        self.edit = Edit::whole(self.overview.frames);
        self.view = View::whole(self.overview.frames);
        self.detail.clear();
        self.warning = match failed {
            Some(e) => why(e),
            None if engine::lost() != 0 => "Some sound was lost",
            None if self.overview.frames >= self.room => "The card is full",
            None => "",
        };
        self.state = State::Edit;
        Ok(())
    }

    fn turn(&mut self) {
        let clicks: [i32; panel::KNOBS] = core::array::from_fn(panel::turned);
        if self.state != State::Edit || clicks == [0; panel::KNOBS] {
            return;
        }
        let (e, total) = (&mut self.edit, self.overview.frames);
        for (end, n) in [(false, clicks[0]), (true, clicks[1])] {
            if n != 0 {
                let last = core::mem::replace(&mut self.turned[usize::from(end)], engine::ms());
                e.trim(end, take::quicker(n, engine::ms().wrapping_sub(last)), &self.view, total);
                self.view.follow(end, e, total);
            }
        }
        if clicks[2] != 0 {
            self.view.zoom(clicks[2], e, total);
        }
        if clicks[3] != 0 {
            e.mono = clicks[3] < 0;
        }
        self.warning = "";
    }

    /// Plays from here, whatever was playing.
    fn start_playing(&mut self, at: u32) {
        self.stop_playing();
        self.playing = Some(Playing { at, from: at, round: false });
    }

    fn stop_playing(&mut self) {
        if self.playing.take().is_some() {
            engine::play();
        }
    }

    /// Shows why it can't work, until HOME.
    fn failed(&mut self, why: &'static str) {
        log!(why);
        self.state = State::Failed(why);
        self.lights();
        self.show(true);
        while panel::pressed() & panel::HOME == 0 {
            app::feed();
            hal_delay_us(10_000);
        }
    }

    /// Keeps the ring full of what's playing.
    fn play(&mut self) -> Result<(), Fail> {
        // Several reads, as a short loop goes round in one.
        for _ in 0..MOST_READS {
            let Some(mut p) = self.playing else { return Ok(()) };
            if engine::waiting() > engine::RING / 2 {
                return Ok(());
            }
            if p.at >= self.edit.end || p.at < self.edit.start {
                if !self.looping {
                    engine::end();
                    if engine::waiting() == 0 {
                        self.playing = None;
                    }
                    return Ok(());
                }
                p = Playing { at: self.edit.start, from: self.edit.start, round: true };
            }
            let gain = self.edit.gain(self.overview.peak(self.edit.start, self.edit.end));
            let frames = self.store.read(p.at, self.edit.end - p.at)?;
            if frames.is_empty() {
                return Err(Fail::Card(kit::fat::READ_ERROR));
            }
            self.edit.preview(frames, gain);
            if engine::put(frames) {
                p.at += frames.len() as u32;
                self.playing = Some(p);
            }
        }
        Ok(())
    }

    /// Reads some more of what's shown, if it's closer than the overview goes.
    fn look_closer(&mut self) -> Result<(), Fail> {
        if let Some((at, most)) = self.detail.wants(&self.view, self.overview) {
            let frames = self.store.read(at, most)?;
            self.detail.add(frames);
        }
        Ok(())
    }

    /// The buttons that do something glow, and what's going on is lit.
    fn lights(&self) {
        let (lit, glow) = match self.state {
            State::Ready => (0, panel::REC | panel::HOME),
            State::Recording => (panel::REC, 0),
            State::Edit => (
                if self.playing.is_some() { panel::PLAY } else { 0 } | if self.edit.normalize { panel::SEL } else { 0 }
                    | if self.looping { panel::SEQ } else { 0 },
                panel::REC | panel::PLAY | panel::SEL | panel::SAVE | panel::HOME | panel::SEQ | panel::low_key() | panel::high_key(),
            ),
            State::Naming => {
                let octaves = panel::OCT_DOWN | panel::OCT_UP;
                let typing = panel::PIANO_KEYS | octaves;
                (panel::held() & typing, typing | panel::SAVE | panel::HOME)
            }
            State::Saving => (panel::SAVE, 0),
            State::Failed(_) => (0, panel::HOME),
            State::Starting => (0, 0),
        };
        panel::lights(lit, glow);
    }

    /// Asks for a name, with one to keep.
    fn name(&mut self) -> Result<(), Fail> {
        self.stop_playing();
        self.warning = "";
        self.naming.give(&self.store.next()?);
        self.state = State::Naming;
        Ok(())
    }

    fn save(&mut self) -> Result<(), Fail> {
        let Some(name) = Name::typed(self.naming.text()) else {
            self.warning = "Type a name first";
            return Ok(());
        };
        self.state = State::Saving;
        self.warning = "";
        self.lights();
        let edited = (&self.edit, &self.view, &self.detail);
        let mut m = model(self.state, self.overview, edited, (None, self.looping), (&self.saved, &self.naming, &self.call), self.room, "");
        self.screen.all(&m);
        let screen = &mut self.screen;
        let made = self.store.save(&name, &self.edit, self.overview, &mut |percent| {
            m.percent = percent;
            screen.show(&mut m);
        });
        match made {
            Ok(()) => {
                log!("saved ", name.bytes(), ", ", self.edit.frames(), " frames");
                self.saved = Some(name);
                // It's made, whatever the card does next: HOME works from here, and a firmware gets its answer.
                self.state = State::Ready;
                if self.call.is_some() { Ok(()) } else { self.ready() }
            }
            Err(e) => {
                self.state = if e == Fail::Exists { State::Naming } else { State::Edit };
                Err(e)
            }
        }
    }

    /// Tells the firmware that opened it what came of it.
    fn answer(&mut self) {
        let Some(call) = &self.call else { return };
        let path = self.saved.as_ref().map(store::Path::of);
        let result = match (&path, self.state) {
            (Some(_), _) => "saved",
            (None, State::Starting | State::Failed(_)) => "failed",
            _ => "nothing",
        };
        let file = path.as_ref().map_or("", store::Path::text).as_bytes();
        match call.answer(&mut self.store.files, result, file) {
            Ok(()) => log!("answered: ", result),
            Err(e) => log!("can't answer: ", why(e)),
        }
    }

    /// One go round: false to leave.
    fn step(&mut self) -> Result<bool, Fail> {
        let pressed = panel::pressed();
        self.turn();
        match self.state {
            State::Ready => {
                if pressed & panel::HOME != 0 {
                    return Ok(false);
                }
                if pressed & panel::REC != 0 {
                    self.record()?;
                }
            }
            State::Recording => {
                let failed = self.take(LEAST).err();
                if failed.is_some() || pressed & panel::REC != 0 || self.overview.frames >= self.room {
                    self.recorded(failed)?;
                }
            }
            State::Edit if pressed & panel::REC != 0 => {
                // Over what there was.
                self.ready()?;
                self.record()?;
            }
            State::Edit => {
                if pressed & panel::SEL != 0 {
                    self.edit.normalize ^= true;
                }
                if pressed & panel::SEQ != 0 {
                    self.looping ^= true;
                }
                if pressed & panel::low_key() != 0 {
                    self.start_playing(self.edit.start);
                }
                if pressed & panel::high_key() != 0 {
                    self.start_playing(self.edit.end.saturating_sub(take::RATE).max(self.edit.start));
                }
                if pressed & panel::PLAY != 0 {
                    if self.playing.is_some() {
                        self.stop_playing();
                    } else {
                        self.start_playing(self.edit.start);
                    }
                }
                if pressed & panel::SAVE != 0 {
                    self.name()?;
                    return Ok(true);
                } else if pressed & panel::HOME != 0 {
                    self.warning = "";
                    self.ready()?;
                }
                self.play()?;
                self.look_closer()?;
            }
            State::Naming => {
                if self.naming.keys(panel::piano(pressed), layer()) {
                    self.warning = "";
                }
                if pressed & panel::SAVE != 0 {
                    self.save()?;
                    // What was asked for is made.
                    return Ok(self.call.is_none() || self.saved.is_none());
                }
                if pressed & panel::HOME != 0 {
                    self.warning = "";
                    self.state = State::Edit;
                }
            }
            _ => {}
        }
        Ok(true)
    }
}

/// The VOL knob squared, as ears hear loudness, and off at the bottom. The SMK-37's isn't read (kit/pot.rs): all of it.
fn volume() {
    if panel::smk() {
        return engine::gain(256);
    }
    pot::poll();
    if let Some(v) = pot::value() {
        let v = u32::from(v).saturating_sub(8);
        engine::gain(v * v >> 12);
    }
}


fn main(lsb_mhz: u32) -> i32 {
    let board = app::board();
    if board != 1 && board != 2 {
        log!("board?");
        return 1;
    }
    panel::board(board == 2);
    board_init(board == 2);
    if !kit::display::init(board) {
        log!("no screen");
        board_restore();
        return 1;
    }
    // Safety: main is called once, and these are only taken here.
    let (store, overview, strip) = unsafe { (STORE.get(), OVERVIEW.get(), STRIP.get()) };
    overview.clear();
    let mut s = Sampler {
        store,
        overview,
        screen: Screen {
            strip,
            look: Look::new(),
            card: CardOff {
                lsb_mhz,
                open: false,
                #[cfg(sampler_test)]
                times: selftest::Times::new(),
            },
            at: 0,
            level: 0,
        },
        state: State::Starting,
        edit: Edit::whole(0),
        view: View::whole(0),
        detail: Detail::new(),
        room: 0,
        playing: None,
        turned: [0; panel::KNOBS],
        looping: false,
        saved: None,
        naming: Naming::new(),
        call: None,
        warning: "",
    };
    s.screen.look.themed();
    // A firmware's colours come with its call, so nothing is shown until the card is read.
    card::open(lsb_mhz);
    let sectors = card::start_card(lsb_mhz);
    log!("card: ", sectors, " sectors");
    if !panel::smk() {
        pot::start();
    }
    #[cfg(sampler_test)]
    selftest::clock_start();
    #[cfg(sampler_test)]
    let mut script = selftest::Script::new();
    engine::start();
    let mounted = if sectors == 0 { Err("No card found") } else { s.store.files.mount(sectors) };
    let result = match mounted {
        Err(e) => {
            card::close();
            s.failed(e);
            1
        }
        Ok(()) => {
            card::fast(lsb_mhz);
            s.screen.card.open = true;
            s.store.files.set_home(app::folder());
            s.call = Call::read(&mut s.store.files);
            if let Some(c) = &s.call {
                log!("opened by ", c.from(), " for ", c.purpose());
                s.screen.look.dress(c.look());
            }
            let mut ok = s.ready();
            while ok.is_ok() || s.state != State::Starting {
                if let Err(e) = ok {
                    // Shown where it happened, and what was recorded can be saved again.
                    log!(why(e));
                    s.warning = why(e);
                    s.stop_playing();
                    if s.state == State::Recording {
                        s.state = State::Ready;
                        engine::listen();
                    }
                }
                app::feed();
                volume();
                s.lights();
                s.show(false);
                #[cfg(sampler_test)]
                script.step(&mut s);
                match s.step() {
                    Ok(true) => ok = Ok(()),
                    Ok(false) => break,
                    Err(e) => ok = Err(e),
                }
            }
            if let (Err(e), State::Starting) = (ok, s.state) {
                s.failed(why(e));
            }
            s.answer();
            card::finish();
            card::close();
            0
        }
    };
    let called = s.call.is_some();
    engine::stop();
    if !panel::smk() {
        pot::stop();
    }
    board_restore();
    if called {
        // The firmware is no longer in RAM: it starts again. The card's launcher is, and gets the app back.
        app::guard(false);
        hal_reset();
    }
    result
}

const _: () = assert!(FRAME == 4);
