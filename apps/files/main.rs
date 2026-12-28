// SPDX-License-Identifier: MIT
//! Looks through the card's folders: plays WAV and MP3 files, reads text and Markdown, and makes folders, renames, moves,
//! copies and deletes. SELECT, or OCT- and OCT+ (< and > on the SMK-37), moves. PLAY opens, and held in a list it shows
//! what else can be done. HOME (SEQ REC) goes back.
//!
//! browse.rs has what the keys do, look.rs what's shown, store.rs what's done on the card, text.rs the reader's lines
//! and play.rs the sound. This is the hardware around them, polled.
#![no_std]
#![cfg_attr(target_arch = "pi32v2", feature(optimize_attribute))]
mod browse;
mod look;
#[path = "../mp3/minimp3.rs"]
mod minimp3;
mod play;
#[path = "../mp3/sound.rs"]
mod sound;
mod store;
mod text;
mod wav;

use core::mem::MaybeUninit;

use browse::{Browser, Input, ROOM, Sounding, Want};
use kit::board::{board_init, board_restore};
use kit::canvas::{Canvas, Hooks, Plain};
use kit::fat::files::Files;
use kit::hw::Reg;
use kit::keys::{self, Keys};
use kit::platform::hal_delay_us;
use kit::{Aligned, Global, app, card, display, log, panel, pot, textentry};
use look::{Line, Look, Model, PEAKS, Page};
use play::{CHUNK, INPUT, Player, State};
use sound::{RING, Sound};
use store::{Kind, List};

const TIMER_CON: Reg = Reg::at::<0x10800>();
const TIMER_COUNT: Reg = Reg::at::<0x10804>();
const TIMER_PERIOD: Reg = Reg::at::<0x10808>();
const TICKS_PER_MS: u32 = 24_000;
/// How often the keys and the screen are looked at.
const TICK_MS: u32 = 12;
const REPEAT_AFTER_MS: u32 = 400;
const REPEAT_EVERY_MS: u32 = 110;
/// What the screen may send at a time while playing, so that the ring is filled again before the rest.
const PLAY_SCREEN_BYTES: u32 = 12288;
/// How often work on the way is drawn, as each drawing takes the card's bus.
const WORK_SHOWN_MS: u32 = 100;

/// A canvas of this many rows: the screen is drawn a strip at a time.
type Strip = Canvas<32>;

static FILES: Global<Files> = Global::new(Files::new());
static LIST: Global<List> = Global::new(List::new());
static ROOM_BUFFER: Global<Aligned<ROOM>> = Global::new(Aligned([0; ROOM]));
static ROWS: Global<[text::Row; text::MOST_ROWS]> = Global::new([text::Row::EMPTY; text::MOST_ROWS]);
// Below the slot, to keep it for the rest: what's drawn, and what it's drawn from. Nothing clears these before main.
// Safety: a NOLOAD section of the slot's linker script, for buffers alone: nothing there is code or the kit's.
#[unsafe(link_section = ".dma")]
static STRIP: Global<MaybeUninit<Strip>> = Global::new(MaybeUninit::uninit());
static DECODER: Global<minimp3::Mp3Dec> = Global::new(minimp3::Mp3Dec::new());
static PCM: Global<[i16; minimp3::MAX_SAMPLES_PER_FRAME]> = Global::new([0; minimp3::MAX_SAMPLES_PER_FRAME]);
static CHUNK_BUFFER: Global<Aligned<CHUNK>> = Global::new(Aligned([0; CHUNK]));
static INPUT_BUFFER: Global<[u8; INPUT]> = Global::new([0; INPUT]);
static RING_BUFFER: Global<[[i16; 2]; RING as usize]> = Global::new([[0; 2]; RING as usize]);

/// Off the stack, as they're 5 KB each and the MP3 decoder needs 17 of its 32.
// Safety: as STRIP's.
#[unsafe(link_section = ".dma")]
static LOOK: Global<MaybeUninit<Look>> = Global::new(MaybeUninit::uninit());
// Safety: as STRIP's.
#[unsafe(link_section = ".dma")]
static MODEL: Global<MaybeUninit<Model>> = Global::new(MaybeUninit::uninit());

kit::app!(main);

fn timer_start() {
    if TIMER_CON.read() & 0xf == (2 << 2) | 1 {
        return;
    }
    TIMER_CON.write(0);
    TIMER_PERIOD.write(u32::MAX);
    TIMER_COUNT.write(0);
    TIMER_CON.write((2 << 2) | 1 | (1 << 14));
}

/// Milliseconds, from a timer that wraps every 179 s, so it has to be read more often than that.
struct Clock {
    ms: u32,
    ticks: u32,
}

impl Clock {
    fn now(&mut self) -> u32 {
        let whole = TIMER_COUNT.read().wrapping_sub(self.ticks) / TICKS_PER_MS;
        self.ticks = self.ticks.wrapping_add(whole * TICKS_PER_MS);
        self.ms = self.ms.wrapping_add(whole);
        self.ms
    }
}

fn card_on(lsb: u32) {
    card::open(lsb);
    card::fast(lsb);
}

/// The card and the screen share SPI1, and the sound has to keep going while the screen is sent.
struct Sending<'a> {
    player: Option<&'a mut Player>,
    lsb: u32,
}

impl Hooks for Sending<'_> {
    fn before(&mut self) {
        card::close();
    }

    fn after(&mut self) {
        card_on(self.lsb);
        if let Some(p) = &mut self.player {
            p.pump();
        }
    }
}

/// The keys as the app takes them: OCT- and OCT+ repeat while held.
struct Pressing {
    keys: Keys,
    repeat_at: u32,
    play_at: u32,
    last: u32,
}

impl Pressing {
    fn read(&mut self, now: u32) -> Input {
        let clicks = panel::turned(panel::SELECT);
        let was = self.keys.buttons;
        panel::scan(&mut self.keys);
        let (held, pressed) = (self.keys.buttons, self.keys.buttons_pressed);
        let moves = keys::PREV | keys::NEXT;
        let mut go = pressed & moves;
        if go != 0 {
            self.repeat_at = now.wrapping_add(REPEAT_AFTER_MS);
        } else if held & moves != 0 && now.wrapping_sub(self.repeat_at) as i32 >= 0 {
            go = held & moves;
            self.repeat_at = now.wrapping_add(REPEAT_EVERY_MS);
        }
        if pressed & keys::PLAY != 0 {
            self.play_at = now;
        }
        let ms = now.wrapping_sub(self.last);
        self.last = now;
        Input {
            ms,
            prev: go & keys::PREV != 0,
            next: go & keys::NEXT != 0,
            clicks,
            back: pressed & keys::BACK != 0,
            play: pressed & keys::PLAY != 0,
            play_up: was & !held & keys::PLAY != 0,
            play_ms: if held & keys::PLAY != 0 { now.wrapping_sub(self.play_at).max(1) } else { 0 },
            pressed: self.keys.piano_pressed,
            held: self.keys.piano,
            layer: textentry::layer(held),
        }
    }
}

/// What there is to say when there's no list: until HOME.
fn message(strip: &mut Strip, look: &mut Look, m: &mut Model, name: &str, info: &str) {
    let smk = m.board == 2;
    m.page = Page::Message;
    (m.title, m.name, m.info) = (Line::of("Files"), Line::of(name), Line::of(info));
    m.bar = Line::of(if smk { "SEQ REC EXIT" } else { "HOME EXIT" });
    look.update(strip, m, &mut Plain);
}

fn main(lsb_mhz: u32) -> i32 {
    timer_start();
    let board = app::board();
    if board == 0 {
        // Its pins aren't known, so nothing is touched.
        log!("which board this is isn't known");
        return 1;
    }
    let mut clock = Clock { ms: 0, ticks: TIMER_COUNT.read() };
    // Safety: each is taken once, here.
    let (files, list, room, rows, strip) =
        unsafe { (FILES.get(), LIST.get(), &mut ROOM_BUFFER.get().0, ROWS.get(), STRIP.get().write(Strip::new())) };
    let (decoder, pcm, chunk, input, ring) =
        unsafe { (DECODER.get(), PCM.get(), CHUNK_BUFFER.get(), INPUT_BUFFER.get(), RING_BUFFER.get()) };
    board_init(board == 2);
    display::init(board);
    // Safety: each is taken once, here.
    let (look, model) = unsafe { (LOOK.get().write(Look::new()), MODEL.get().write(Model::new(board))) };
    message(strip, look, model, "Reading the card", "");
    let mut pressing = Pressing { keys: Keys::default(), repeat_at: 0, play_at: 0, last: clock.now() };
    // The key that started this, still held, doesn't count.
    panel::start(board == 2);
    panel::scan(&mut pressing.keys);
    let volume = board == 1;
    if volume {
        pot::start();
    }
    card::open(lsb_mhz);
    let sectors = card::start_card(lsb_mhz);
    let mounted = if sectors == 0 { Err("No card found") } else { files.mount(sectors) };
    let mut browser = Browser::new(files, list, room, rows, board);
    let ready = mounted.and_then(|()| browser.start());
    if let Err(e) = ready {
        log!(e);
        card::close();
        message(strip, look, model, "Can't read the card", e);
        panel::lights(0, panel::back());
        while !pressing.read(clock.now()).back {
            app::feed();
            hal_delay_us(TICK_MS * 1000);
        }
    } else {
        let sound = Sound {
            audio: kit::audio::start(),
            ring,
            head: 0,
            tail: 0,
            muted: false,
            primed: false,
            short_halves: 0,
            gain: volume.then_some(0),
        };
        let mut player = Player::new(sound, decoder, pcm, chunk, input);
        run(&mut browser, &mut player, strip, look, model, &mut pressing, &mut clock, lsb_mhz);
        if let Err(e) = browser.files().flush() {
            log!("flush: ", e);
        }
    }
    if volume {
        pot::stop();
    }
    if sectors != 0 {
        card::open(lsb_mhz);
        card::finish();
        card::close();
    }
    panel::stop();
    board_restore();
    0
}

#[allow(clippy::too_many_arguments)]
fn run(
    browser: &mut Browser<'_>,
    player: &mut Player,
    strip: &mut Strip,
    look: &mut Look,
    model: &mut Model,
    pressing: &mut Pressing,
    clock: &mut Clock,
    lsb: u32,
) {
    let mut ticked = clock.now();
    let mut drawn = ticked;
    loop {
        app::feed();
        // The ring first. With it full, or no sound, the keys and the screen.
        match player.turn(browser.files()) {
            Ok(true) => {}
            Ok(false) => {
                if player.state == State::Off {
                    hal_delay_us(1000);
                }
            }
            Err(e) => {
                player.stop();
                browser.no_sound(store::say(e.into()));
            }
        }
        let now = clock.now();
        if now.wrapping_sub(ticked) < TICK_MS {
            continue;
        }
        ticked = now;
        let i = pressing.read(now);
        let on = player.state != State::Off;
        browser.sounding = Sounding {
            on,
            paused: player.state == State::Paused,
            seconds: player.seconds(),
            total: player.total,
            kbps: player.kbps,
            played: if on { player.played(PEAKS as u32) } else { 0 },
        };
        let want = browser.tick(&i, &mut |w| {
            let now = clock.now();
            if model.page == Page::Work && now.wrapping_sub(drawn) < WORK_SHOWN_MS {
                return true;
            }
            drawn = now;
            model.page = Page::Work;
            (model.title, model.right) = (Line::of("Files"), Line::EMPTY);
            (model.name, model.info, model.percent) = (Line::of(w.title), w.line, w.percent);
            model.bar = Line::of(if model.board == 2 { "SEQ REC STOP" } else { "HOME STOP" });
            model.keys = Line::EMPTY;
            strip.budget(0);
            look.update(strip, model, &mut Sending { player: None, lsb });
            panel::lights(0, panel::back());
            panel::scan(&mut pressing.keys);
            pressing.keys.buttons_pressed & keys::BACK == 0
        });
        match want {
            Want::Nothing => {}
            Want::Leave => {
                player.stop();
                return;
            }
            Want::Start => {
                let (path, wave) = (*browser.path(), browser.wave());
                debug_assert!(wave.is_some() || browser.kind() == Kind::Song);
                if let Err(e) = player.start(browser.files(), &path, wave) {
                    browser.no_sound(store::say(e.into()));
                }
            }
            Want::Toggle => player.toggle(),
            Want::Stop => {
                if player.sound.short_halves != 0 {
                    log!(player.sound.short_halves, " short halves");
                }
                player.stop();
            }
        }
        let playing = matches!(player.state, State::On | State::Last);
        if browser.typing() {
            textentry::lights(i.layer, panel::PLAY | panel::back());
        } else {
            let (prev, next) = panel::prev_next();
            panel::lights(if playing { panel::PLAY } else { 0 }, prev | next | panel::PLAY | panel::back());
        }
        browser.model(model);
        strip.budget(if playing { PLAY_SCREEN_BYTES } else { 0 });
        look.update(strip, model, &mut Sending { player: Some(player), lsb });
    }
}
