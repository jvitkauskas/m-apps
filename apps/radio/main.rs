// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! Radio: internet radio stations over WiFi, MP3 by http or https. The stations are radio-browser.info's: the popular
//! ones, by country, by genre or by name; the favorites are kept in /RADIO.TXT. REC records what's heard to a WAV in
//! /samples. It joins the network /WIFI.TXT names, which the WiFi app keeps.
//!
//! browse.rs has what the keys do and look.rs what's shown; list.rs reads the lists, favorites.rs and record.rs are the
//! card's. dns.rs, call.rs, http.rs, tls.rs (BearSSL) and fetch.rs get a stream, play.rs decodes it, and out.rs is the
//! sound's way out, in a tick. The radio and the IP layer are the WiFi app's, tcp.rs Card Share's, the decoder MP3
//! Player's. This is the hardware around them, polled.
#![no_std]
#![cfg_attr(target_arch = "pi32v2", feature(asm_experimental_arch))]
#![cfg_attr(target_arch = "pi32v2", feature(optimize_attribute))]

#[path = "../wifi/bsp"]
mod bsp {
    pub mod ble_rf_tables;
    pub mod fm1_ble;
    pub mod fm1_ble_rf;
    pub mod fm1_cc;
    pub mod fm1_irq;
    pub mod fm1_rf_cal;
    pub mod fm1_time;
    pub mod fm1_wifi;
    pub mod fm1_wifi_wlc;
}
mod browse;
mod call;
mod dns;
mod favorites;
mod fetch;
#[allow(dead_code)] // (the WiFi app's: scanning, saving the list, ... aren't used here)
#[path = "../wifi/frames.rs"]
mod frames;
mod http;
mod list;
mod look;
#[path = "../mp3/minimp3.rs"]
mod minimp3;
#[allow(dead_code)]
#[path = "../wifi/net.rs"]
mod net;
#[allow(dead_code)]
#[path = "../wifi/network.rs"]
mod network;
mod out;
mod play;
mod record;
#[path = "../wifi/sha1hw.rs"]
mod sha1hw;
#[allow(dead_code)] // (Card Share's: it takes connections, this opens them)
#[path = "../share/tcp.rs"]
mod tcp;
#[allow(dead_code)] // (Files': its characters for a name are used here)
#[path = "../files/text.rs"]
mod text;
mod tls;
#[path = "../wifi/wifi_crypto.rs"]
mod wifi_crypto;
#[path = "../wifi/wifi_ip.rs"]
mod wifi_ip;
#[path = "../wifi/wifi_sta.rs"]
mod wifi_sta;
#[allow(dead_code)]
#[path = "../wifi/wifilist.rs"]
mod wifilist;
mod words;

use browse::{Browser, Input, Status, Want};
use bsp::fm1_ble::rng32;
use bsp::fm1_time::{self, ticks};
use call::{Call, Called, DNS_FROM};
use core::mem::MaybeUninit;
use favorites::Favorites;
use fetch::{Fetch, Phase, Pipe};
use http::Text;
use kit::board::{board_init, board_restore};
use kit::canvas::{Canvas, Plain};
use kit::fat::files::{Fail, Files};
use kit::hw::{Reg, bit, sync_cpu};
use kit::keys;
use kit::platform::{hal_delay_us, hal_timer_clock};
use kit::{Global, app, card, display, log, panel, pot, textentry};
use list::{Got, List, Reader, Reads};
use look::{Look, Model, Page};
use minimp3::{MAX_SAMPLES_PER_FRAME, Mp3Dec};
use net::{Radio, Segments};
use network::Joined;
use play::{INPUT, Player};
use record::Recorder;
use tls::Tls;
use wifilist::List as Networks;
use words::Line;

kit::app!(main);

/// A connection: a station's, and the one a list comes by meanwhile.
type Tcp = tcp::Tcp<1, &'static mut [u8], &'static mut [u8]>;
/// Their rings, in and out.
struct Rings {
    station: ([u8; 32768], [u8; 2048]),
    list: ([u8; 4096], [u8; 512]),
}
const MSS: u16 = 1460;
const IP_MAX: usize = 1500;
/// CCK 11 Mb/s, for what little goes out.
const RATE: u32 = bsp::fm1_wifi::txwi(0, 3);
/// A station starts, or starts again after running dry, with this much waiting, or this long after the first of it.
const START_BYTES: usize = 24 * 1024;
const START_MS: u32 = 2000;
/// The station has run dry with this many frames left to hear.
const DRY: u32 = 576;
const ANSWER_MS: u32 = 15_000;
const SILENT_MS: u32 = 8000;
const AGAIN_MS: u32 = 3000;
const REDIRECTS: u32 = 5;
/// A list is given this long from the last of it that came, and is asked for again this often.
const LIST_MS: u32 = 8000;
const LIST_TRIES: u32 = 2;
const LISTS: &[u8] = b"http://all.api.radio-browser.info/";
const KEYS_EVERY_MS: u32 = 12;
const REPEAT_AFTER_MS: u32 = 400;
const REPEAT_EVERY_MS: u32 = 110;
/// What the screen may send at a time, so that the network isn't left waiting.
const SCREEN_BYTES: u32 = 7680;

/// A canvas of this many rows: the screen is drawn a strip at a time.
type Strip = Canvas<16>;

static RINGS: Global<Rings> = Global::new(Rings { station: ([0; 32768], [0; 2048]), list: ([0; 4096], [0; 512]) });
static FETCH: Global<Fetch> = Global::new(Fetch::new());
static DECODER: Global<Mp3Dec> = Global::new(Mp3Dec::new());
static PCM: Global<[i16; MAX_SAMPLES_PER_FRAME]> = Global::new([0; MAX_SAMPLES_PER_FRAME]);
static INPUT_BUFFER: Global<[u8; INPUT]> = Global::new([0; INPUT]);
static LIST: Global<List> = Global::new(List::new());
static FAVORITES: Global<Favorites> = Global::new(Favorites::new());
#[cfg(radio_log)]
static REPORT: Global<Text<2048>> = Global::new(Text::new());
// Below the slot, to keep it for the rest. Nothing clears these before main: each is written before it's read.
// Safety: a NOLOAD section of the slot's linker script, for buffers alone: nothing there is code or the kit's.
#[unsafe(link_section = ".dma")]
static RECORD: Global<[u8; tls::BUFFER]> = Global::new([0; tls::BUFFER]);
/// The networks and the file they're from, and then what gets a list.
// Safety: as RECORD's.
#[unsafe(link_section = ".dma")]
static SHARED: Global<MaybeUninit<Shared>> = Global::new(MaybeUninit::uninit());
// Safety: as RECORD's.
#[unsafe(link_section = ".dma")]
static FILES: Global<MaybeUninit<Files>> = Global::new(MaybeUninit::uninit());

// Safety: as RECORD's.
#[unsafe(link_section = ".dma")]
static STRIP: Global<MaybeUninit<Strip>> = Global::new(MaybeUninit::uninit());
// Safety: as RECORD's.
#[unsafe(link_section = ".dma")]
static LOOK: Global<MaybeUninit<Look>> = Global::new(MaybeUninit::uninit());
// Safety: as RECORD's.
#[unsafe(link_section = ".dma")]
static MODEL: Global<MaybeUninit<Model>> = Global::new(MaybeUninit::uninit());

/// Never both: the networks are read from the card before the first list is.
#[allow(clippy::large_enum_variant)]
enum Shared {
    Networks(Networks, [u8; 4096]),
    Reader(Reader),
}

// ---- the clock (as the WiFi app's: 320 MHz from the card's 360, and back) ----

const CLK_CON: Reg = Reg::at::<0x1000c>();
const CLK_SEL: Reg = Reg::at::<0x10014>();

fn clock_set(byte: u32) {
    CLK_CON.clear(bit(8));
    sync_cpu();
    CLK_SEL.write((CLK_SEL.read() & !255) | byte);
    sync_cpu();
    CLK_CON.set(bit(8));
    sync_cpu();
}


fn us_since(t: u32) -> u32 {
    ticks().wrapping_sub(t) / fm1_time::TICKS_PER_US
}

// ---- the network side ----

impl tcp::Wire for Segments<'_> {
    fn segment(&mut self, _dst: u32) -> Option<&mut [u8]> {
        Some(self.room(IP_MAX - 20))
    }
    fn send(&mut self, dst: u32, len: usize) {
        self.out(dst, len);
    }
}

impl Pipe for Tcp {
    fn read(&mut self, to: &mut [u8]) -> usize {
        let n = self.peek(0, 0, to);
        self.take(0, n);
        n
    }
    fn write(&mut self, from: &[u8]) -> usize {
        Tcp::write(self, 0, from)
    }
    fn ended(&self) -> bool {
        self.closed(0) || self.eof(0)
    }
}

impl call::Line for Tcp {
    fn open(&mut self, radio: &mut Radio, port: u16, ip: u32, to: u16, now: u32) {
        self.connect(&mut radio.segments(), 0, port, ip, to, now);
    }
    fn up(&self) -> bool {
        self.conn(0) != 0
    }
    fn down(&self) -> bool {
        self.closed(0)
    }
}

// ---- a station ----

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Stopped,
    Calling,
    Fetching,
    /// Failed: tried again after a while.
    Again,
}

struct Station {
    step: Step,
    call: Call,
    /// When this step began, and when the last bytes came.
    at: u32,
    heard: u32,
    bytes: u32,
    redirects: u32,
    began: u32,
    why: &'static str,
    /// Waiting for enough to start on, since the first of it came.
    filling: Option<u32>,
    f: Figures,
}

/// How a station did, for the log.
#[derive(Default)]
struct Figures {
    connect_ms: u32,
    sound_ms: u32,
    stalls: u32,
    fails: u32,
}

impl Station {
    fn fail(&mut self, now: u32, why: &'static str) {
        log!("station: ", why);
        out::mute(true);
        (self.why, self.step, self.at) = (why, Step::Again, now);
        self.f.fails += 1;
    }

    /// Calls the fetch's host.
    fn call(&mut self, now: u32, fetch: &Fetch) {
        (self.step, self.at) = (Step::Calling, now);
        match http::split(fetch.url.bytes()) {
            Some(u) => self.call.start(now, &u),
            None => self.fail(now, "Not a web address"),
        }
    }

    fn stop(&mut self, radio: &mut Radio, tcp: &mut Tcp, player: &mut Player) {
        tcp.abort(&mut radio.segments(), 0);
        out::mute(true);
        player.clear();
        (self.step, self.filling, self.redirects) = (Step::Stopped, None, 0);
    }

    fn start(&mut self, now: u32, radio: &mut Radio, tcp: &mut Tcp, player: &mut Player, fetch: &mut Fetch, url: &[u8]) {
        self.stop(radio, tcp, player);
        fetch.url.set(url);
        fetch.titles.start(0);
        self.call(now, fetch);
    }

    fn playing(&self, fetch: &Fetch) -> bool {
        self.step == Step::Fetching && fetch.phase == Phase::Playing && self.filling.is_none()
    }

    fn words(&self, fetch: &Fetch) -> &'static str {
        match self.step {
            Step::Stopped => "Stopped",
            Step::Calling if self.call.naming() => "Finding it...",
            Step::Calling => "Connecting...",
            Step::Again => self.why,
            Step::Fetching if self.playing(fetch) => "Playing",
            Step::Fetching if fetch.phase == Phase::Playing => "Buffering...",
            Step::Fetching => "Connecting...",
        }
    }

    /// Goes on, up to putting its sound in the ring.
    fn turn(&mut self, now: u32, radio: &mut Radio, tcp: &mut Tcp, fetch: &mut Fetch, tls: &mut Tls, player: &mut Player) {
        if tcp.st.bytes_in != self.bytes {
            (self.bytes, self.heard) = (tcp.st.bytes_in, now);
        }
        match self.step {
            Step::Stopped => {}
            Step::Calling => {
                let Some(u) = http::split(fetch.url.bytes()) else { return };
                match self.call.turn(now, radio, &u, tcp) {
                    Called::Waiting => {}
                    Called::Failed(why) => self.fail(now, why),
                    Called::Up => {
                        self.f.connect_ms = now.wrapping_sub(self.began);
                        let mut seed = [0u8; 32];
                        for b in seed.chunks_exact_mut(4) {
                            b.copy_from_slice(&(rng32() ^ ticks()).to_le_bytes());
                        }
                        fetch.start(tls, &seed);
                        (self.step, self.at, self.heard) = (Step::Fetching, now, now);
                    }
                }
            }
            Step::Fetching => self.fetch(now, radio, tcp, fetch, tls, player),
            Step::Again => {}
        }
    }

    fn fetch(&mut self, now: u32, radio: &mut Radio, tcp: &mut Tcp, fetch: &mut Fetch, tls: &mut Tls, player: &mut Player) {
        let was = fetch.phase;
        fetch.turn(tcp, tls);
        match fetch.phase {
            Phase::Failed(why) => {
                if fetch.tls_error != 0 {
                    log!("TLS error ", fetch.tls_error);
                }
                self.fail(now, why);
            }
            Phase::Elsewhere => {
                tcp.abort(&mut radio.segments(), 0);
                self.redirects += 1;
                if self.redirects > REDIRECTS {
                    self.fail(now, "Sent round in circles");
                } else {
                    self.call(now, fetch);
                }
            }
            Phase::Playing => {
                if was != Phase::Playing {
                    self.filling = Some(now);
                }
                if let Some(since) = self.filling {
                    let waiting = tcp.avail(0);
                    if waiting >= START_BYTES || waiting != 0 && now.wrapping_sub(since) >= START_MS {
                        self.filling = None;
                        if self.f.sound_ms == 0 {
                            self.f.sound_ms = now.wrapping_sub(self.began);
                        }
                    }
                }
                if self.filling.is_none() {
                    // The ring is filled first, and then heard.
                    let more = player.turn(&mut |b| fetch.sound(tcp, tls, b));
                    if out::muted() && out::level() >= out::RING / 2 {
                        out::mute(false);
                    }
                    if !more && out::level() < DRY {
                        if fetch.ended(tcp, tls) {
                            self.fail(now, "The stream ended");
                        } else {
                            // Dry: quiet until there's enough again.
                            self.f.stalls += 1;
                            self.filling = Some(now);
                            out::mute(true);
                        }
                    }
                }
                if self.step == Step::Fetching && now.wrapping_sub(self.heard) > SILENT_MS {
                    self.fail(now, "It went quiet");
                }
            }
            _ if now.wrapping_sub(self.at) > ANSWER_MS => self.fail(now, "No answer"),
            _ => {}
        }
    }
}

// ---- a list ----

/// Gets a list from radio-browser.info, while a station plays.
struct Getter {
    on: bool,
    call: Call,
    reads: Reads,
    path: Text<200>,
    /// How much of the request has gone, once the connection is up.
    sent: Option<usize>,
    at: u32,
    from: u32,
    tries: u32,
}

impl Getter {
    fn begin(&mut self, now: u32, reader: &mut Reader, list: &mut List) {
        (self.on, self.sent, self.at) = (true, None, now);
        if let Some(u) = http::split(LISTS) {
            self.call.start(now, &u);
        }
        reader.start(self.reads, self.from, list);
    }

    /// Some when it's over.
    fn turn(&mut self, now: u32, radio: &mut Radio, tcp: &mut Tcp, reader: &mut Reader, list: &mut List) -> Option<Result<(), &'static str>> {
        let u = http::split(LISTS)?;
        let mut why = match self.sent {
            None => match self.call.turn(now, radio, &u, tcp) {
                Called::Waiting => None,
                Called::Failed(_) => Some("The list isn't there now"),
                Called::Up => {
                    (self.sent, self.at) = (Some(0), now);
                    None
                }
            },
            Some(sent) => {
                // The request, in as many pieces as it goes.
                let parts = [b"GET ", self.path.bytes(), b" HTTP/1.0\r\nHost: ", u.host,
                    b"\r\nUser-Agent: m-apps-radio/0.1\r\nConnection: close\r\n\r\n"];
                let mut skip = sent;
                for p in parts {
                    if skip >= p.len() {
                        skip -= p.len();
                        continue;
                    }
                    let n = Pipe::write(tcp, &p[skip..]);
                    self.sent = self.sent.map(|s| s + n);
                    if n < p.len() - skip {
                        break;
                    }
                    skip = 0;
                }
                None
            }
        };
        let mut b = [0u8; 256];
        while why.is_none() && self.sent.is_some() {
            let n = Pipe::read(tcp, &mut b);
            if n == 0 {
                if tcp.ended() {
                    why = Some("The list broke off");
                }
                break;
            }
            self.at = now;
            for &c in &b[..n] {
                match reader.feed(c, list) {
                    Got::More => {}
                    Got::Done => {
                        self.end(radio, tcp);
                        return Some(Ok(()));
                    }
                    Got::Failed(e) => {
                        why = Some(e);
                        break;
                    }
                }
            }
        }
        if self.sent.is_some() && now.wrapping_sub(self.at) > LIST_MS {
            why = Some("The list didn't come");
        }
        let why = why?;
        log!("list: ", why);
        self.end(radio, tcp);
        self.tries += 1;
        if self.tries < LIST_TRIES {
            self.begin(now, reader, list);
            return None;
        }
        Some(Err(why))
    }

    fn end(&mut self, radio: &mut Radio, tcp: &mut Tcp) {
        tcp.abort(&mut radio.segments(), 0);
        self.on = false;
    }
}

// ---- the card, which has the screen's bus ----

fn on_card<T>(lsb: u32, f: impl FnOnce() -> T) -> T {
    card::open(lsb);
    card::fast(lsb);
    let r = f();
    card::close();
    r
}

fn say(e: Fail) -> &'static str {
    log!("card: ", match e {
        Fail::Card(e) => e,
        Fail::Full => "full",
        _ => "refused",
    });
    match e {
        Fail::Full => "The card is full",
        _ => "The card failed",
    }
}

// ---- the keys ----

/// The keys as the app takes them: OCT- and OCT+ repeat while held.
struct Pressing {
    held: u64,
    repeat_at: u32,
    play_at: u32,
    last: u32,
    /// The button that records: REC, or FX on the SMK-37, whose REC goes back.
    record: u64,
}

impl Pressing {
    fn read(&mut self, now: u32) -> Input {
        let clicks = panel::turned(panel::SELECT);
        let (was, new) = (self.held, panel::pressed());
        self.held = panel::held();
        let (prev, next) = panel::prev_next();
        let mut go = new & (prev | next);
        if go != 0 {
            self.repeat_at = now.wrapping_add(REPEAT_AFTER_MS);
        } else if self.held & (prev | next) != 0 && now.wrapping_sub(self.repeat_at) as i32 >= 0 {
            go = self.held & (prev | next);
            self.repeat_at = now.wrapping_add(REPEAT_EVERY_MS);
        }
        if new & panel::PLAY != 0 {
            self.play_at = now;
        }
        let ms = now.wrapping_sub(self.last);
        self.last = now;
        let (piano, buttons) = panel::as_keys(self.held);
        let down = self.held & panel::PLAY != 0;
        Input {
            ms,
            prev: go & prev != 0,
            next: go & next != 0,
            clicks,
            back: new & panel::back() != 0,
            play: new & panel::PLAY != 0,
            play_up: (was | new) & panel::PLAY != 0 && !down,
            play_ms: if down { now.wrapping_sub(self.play_at).max(1) } else { 0 },
            record: new & self.record != 0,
            pressed: panel::as_keys(new).0,
            held: piano,
            layer: textentry::layer(buttons & (keys::OCT_DOWN | keys::OCT_UP)),
        }
    }
}

// ---- the app ----

/// What there is to say in place of a list.
fn message(strip: &mut Strip, look: &mut Look, m: &mut Model, name: &str, info: &str, bar: &str) {
    m.page = Page::Message;
    (m.title, m.name, m.info, m.bar) = (Line::of("Radio"), Line::of(name), Line::of(info), Line::of(bar));
    look.update(strip, m, &mut Plain);
}

fn main(lsb_mhz: u32) -> i32 {
    let board = app::board();
    if board == 0 {
        // Its pins aren't known, so nothing is touched.
        log!("which board this is isn't known");
        return 1;
    }
    let clock_byte = CLK_SEL.read() & 255;
    let lsb = if clock_byte == 6 {
        clock_set(2);
        hal_timer_clock(53);
        53
    } else {
        lsb_mhz
    };
    run(board, lsb);
    if clock_byte == 6 {
        clock_set(6);
        hal_timer_clock(lsb_mhz);
    }
    0
}

fn run(board: u32, lsb: u32) {
    let smk = board == 2;
    #[cfg(radio_log)]
    stack().fill(UNUSED);
    fm1_time::init();
    board_init(smk);
    display::init(board);
    // Safety: each is taken here once, the only reference to it; those not cleared before main are written whole first.
    let (strip, look, model, shared, files, favorites) = unsafe {
        (STRIP.get().write(Strip::new()), LOOK.get().write(Look::new()), MODEL.get().write(Model::new()), SHARED.get(),
            FILES.get().write(Files::new()), FAVORITES.get())
    };
    let exit = if smk { "SEQ REC EXIT" } else { "HOME EXIT" };
    message(strip, look, model, "Reading the card", "", "");

    // The card: the networks, and which stations are favorites.
    let Shared::Networks(networks, text) = shared.write(Shared::Networks(Networks::new(), [0; 4096])) else { return };
    card::open(lsb);
    let sectors = card::start_card(lsb);
    card::fast(lsb);
    let mounted = sectors != 0 && files.mount(sectors).is_ok();
    if mounted {
        record::find_room(files);
    }
    if mounted {
        let got = files.read("WIFI.TXT", 0, text).unwrap_or(0);
        networks.read(&text[..got]);
        if let Err(e) = favorites.read(files, None) {
            say(e);
        }
    }
    card::close();

    let mut trouble = None;
    if !mounted {
        trouble = Some(("Can't read the card", ""));
    } else if networks.count == 0 {
        trouble = Some(("No network yet", "Choose one in the WiFi app."));
    } else {
        // Safety: once.
        let mut radio = unsafe { Radio::claim() };
        let network = &networks.net[networks.in_use.min(networks.count - 1)];
        let name = Line::theirs(network.ssid());
        message(strip, look, model, "Joining WiFi", name.as_str(), exit);
        // HOME leaves while it joins too, when the panel's tick is off.
        keys::init(smk);
        let mut joined = Joined::default();
        if let Some(why) = radio.join(network.ssid(), network.pass(), keys::back_held, |_| {}, &mut joined) {
            log!("join: ", why);
            if why != network::STOPPED {
                trouble = Some(("Can't join the WiFi", why));
            }
        } else {
            log!("joined in ", joined.ms, " ms, signal ", i32::from(joined.rssi), " dBm");
            let Shared::Reader(reader) = shared.write(Shared::Reader(Reader::new())) else { return };
            if !listen(smk, lsb, &mut radio, strip, look, model, reader, files, favorites) {
                trouble = Some(("The WiFi is gone", ""));
            }
        }
        radio.off();
    }
    if let Some((what, why)) = trouble {
        log!(what);
        message(strip, look, model, what, why, exit);
        panel::start(smk);
        panel::pressed(); // (what opened this)
        panel::lights(0, panel::back());
        while panel::pressed() & panel::back() == 0 {
            app::feed();
            hal_delay_us(10_000);
        }
        panel::stop();
    }
    if sectors != 0 {
        card::open(lsb);
        card::finish();
        card::close();
    }
    board_restore();
}

#[cfg(radio_log)]
const UNUSED: u32 = 0x5AC3_B71E;

/// The stack from its bottom to a bit below what's in use.
#[cfg(radio_log)]
fn stack() -> &'static mut [u32] {
    unsafe extern "C" {
        static mut __main_stack_bottom: u32;
    }
    let here = 0u32;
    let bottom = &raw mut __main_stack_bottom;
    let words = (&raw const here as usize - bottom as usize) / 4 - 256;
    // Safety: nothing is there yet, or what's there is only read.
    unsafe { core::slice::from_raw_parts_mut(bottom, words) }
}

/// The figures of the station so far, for /RADIO.LOG.
#[cfg(radio_log)]
fn tell(name: &[u8], s: &Station, player: &Player, tcp: &Tcp, longest_us: u32) {
    // Safety: only here and at the end, one after the other.
    let report = unsafe { REPORT.get() };
    report.add(name);
    for (what, v) in [
        (": connect ms ", s.f.connect_ms), (", sound ms ", s.f.sound_ms), (", stalls ", s.f.stalls), (", fails ", s.f.fails),
        (", short halves ", out::short_halves()), (", kbps ", player.kbps), (", hz ", player.hz()),
        (", s ", (player.done / 1000) * 1000 / player.hz().max(1)), (", KB in ", tcp.st.bytes_in / 1024),
        (", out of order ", tcp.st.held + tcp.st.dropped_order), (", skipped B ", player.skipped),
        (", longest turn us ", longest_us),
        (", stack never used ", 4 * stack().iter().take_while(|&&w| w == UNUSED).count() as u32),
    ] {
        report.add(what.as_bytes());
        report.add(Line::EMPTY.number(v).text());
    }
    report.add(b" ");
    report.add(s.why.as_bytes());
    report.add(b"\r\n");
}

fn status<'a>(s: &Station, fetch: &'a Fetch, player: &Player, recorder: &Recorder) -> Status<'a> {
    Status {
        on: s.step != Step::Stopped, playing: s.playing(fetch), words: s.words(fetch), bad: s.step == Step::Again,
        title: fetch.titles.title.bytes(), kbps: player.kbps, recording: recorder.on.then(|| recorder.seconds()),
    }
}

/// Until HOME; false if the network went.
#[allow(clippy::too_many_arguments)]
fn listen(
    smk: bool, lsb: u32, radio: &mut Radio, strip: &mut Strip, look: &mut Look, model: &mut Model, reader: &mut Reader,
    files: &mut Files, favorites: &mut Favorites,
) -> bool {
    radio.take_client(DNS_FROM);
    radio.data_rate(RATE);
    // Safety: each is taken here once; the TLS state too.
    let (rings, fetch, decoder, pcm, input, list, mut tls) = unsafe {
        (RINGS.get(), FETCH.get(), DECODER.get(), PCM.get(), INPUT_BUFFER.get(), LIST.get(),
            Tls::claim(RECORD.get()))
    };
    let (tcp, small) = (&mut Tcp::lent(&mut rings.station.0, &mut rings.station.1), &mut Tcp::lent(&mut rings.list.0, &mut rings.list.1));
    let mut player = Player::new(decoder, pcm, input);
    let mut recorder = Recorder::new();
    if smk {
        // No knob is read there.
        out::volume(out::FULL);
    } else {
        pot::start();
    }
    out::start(smk);

    tcp.listen(0, MSS, MSS);
    small.listen(0, MSS, MSS);
    (tcp.ip, small.ip) = (radio.address(), radio.address());
    tcp.rand = Some(rng32);
    small.rand = Some(rng32);
    // The station's ports are even, and the lists' odd.
    let port = 49_200 + (rng32() % 4000) as u16 * 2;
    let start = radio.now_ms();
    let mut s = Station {
        step: Step::Stopped, call: Call::new(port), at: 0, heard: 0, bytes: 0, redirects: 0, began: 0, why: "",
        filling: None, f: Figures::default(),
    };
    let mut getter = Getter {
        on: false, call: Call::new(port + 1), reads: Reads::Stations, path: Text::new(), sent: None, at: 0, from: 0, tries: 0,
    };
    let mut browser = Browser::new(list, favorites, smk);
    let mut pressing = Pressing {
        held: 0, repeat_at: 0, play_at: 0, last: start, record: if smk { panel::SEL } else { panel::REC },
    };
    let (mut keyed, mut turned, mut longest) = (start, ticks(), 0);
    let mut joined = true;
    loop {
        let now = radio.now_ms();
        longest = us_since(turned).max(longest);
        turned = ticks();

        // What came, and what's owed.
        let us = tcp.ip;
        radio.serve(16, &mut |segs, src, seg| {
            if seg.get(3).is_some_and(|p| p & 1 != 0) {
                small.rx(segs, now, src, us, seg);
            } else {
                tcp.rx(segs, now, src, us, seg);
            }
        }, &mut |_, _, sport, m| {
            s.call.heard(sport, m);
            getter.call.heard(sport, m);
        });
        tcp.poll(&mut radio.segments(), now);
        small.poll(&mut radio.segments(), now);

        s.turn(now, radio, tcp, fetch, &mut tls, &mut player);
        if s.step == Step::Again && now.wrapping_sub(s.at) > AGAIN_MS && let Some(n) = &browser.now {
            s.start(now, radio, tcp, &mut player, fetch, n.url.bytes());
        }
        if getter.on {
            if !browser.loading() {
                getter.end(radio, small);
            } else if let Some(r) = getter.turn(now, radio, small, reader, browser.list) {
                browser.loaded(r);
            }
        }

        // The recorder: what it's behind by comes before anything that would add to it.
        if recorder.waiting() || recorder.on && !matches!(s.step, Step::Fetching) {
            let ended = !matches!(s.step, Step::Fetching);
            match on_card(lsb, || recorder.turn(files, 1024)) {
                Ok(room) if room && !ended => {}
                Ok(_) => keep(lsb, &mut recorder, files, &mut browser),
                Err(e) => {
                    let _ = on_card(lsb, || recorder.stop(files));
                    browser.say(Line::of(say(e)));
                }
            }
        }

        if radio.lost() {
            log!("the access point let us go");
            joined = false;
            break;
        }
        if now.wrapping_sub(keyed) < KEYS_EVERY_MS {
            continue;
        }
        keyed = now;
        app::feed();
        if !smk {
            pot::poll();
            // The knob squared, as ears hear loudness, and off at the bottom.
            let v = u32::from(pot::value().unwrap_or(0)).saturating_sub(8);
            out::volume((v * v * 262) >> 16);
        }
        let i = pressing.read(now);
        let mut want = browser.tick(&i, &status(&s, fetch, &player, &recorder));
        loop {
            match want {
                Want::Nothing => break,
                Want::Leave => break,
                Want::Ask(reads) => {
                    browser.request(&mut getter.path);
                    small.abort(&mut radio.segments(), 0);
                    (getter.reads, getter.from, getter.tries) = (reads, browser.from(), 0);
                    getter.begin(now, reader, browser.list);
                }
                Want::Favorites => {
                    let r = on_card(lsb, || browser.favorites.read(files, Some(browser.list))).map_err(say);
                    browser.loaded(r);
                }
                Want::Recent => {
                    let r = on_card(lsb, || favorites::recent(files, browser.list)).map_err(say);
                    browser.loaded(r);
                }
                Want::Heard => {
                    if let Err(e) = on_card(lsb, || browser.was_heard(files)) {
                        log!("heard: ", say(e));
                    }
                }
                Want::Favorite(add) => {
                    let r = on_card(lsb, || browser.favorite_on(files, add)).map_err(|e| match e {
                        Fail::Full if browser.favorites.count == favorites::MOST => "That's all it can keep",
                        e => say(e),
                    });
                    want = browser.faved(add, r);
                    continue;
                }
                Want::Listen | Want::Stop => {
                    #[cfg(radio_log)]
                    if s.step != Step::Stopped {
                        tell(fetch.url.bytes(), &s, &player, tcp, longest);
                    }
                    (s.f, s.why, s.began) = (Figures::default(), "", now);
                    tcp.st = tcp::Stats::default();
                    longest = 0;
                    match &browser.now {
                        Some(n) if want == Want::Listen => s.start(now, radio, tcp, &mut player, fetch, n.url.bytes()),
                        _ => s.stop(radio, tcp, &mut player),
                    }
                }
                Want::Record => {
                    if let Err(e) = on_card(lsb, || recorder.start(files)) {
                        browser.say(Line::of(say(e)));
                    }
                }
                Want::Keep => keep(lsb, &mut recorder, files, &mut browser),
            }
            break;
        }
        if want == Want::Leave {
            break;
        }
        let st = status(&s, fetch, &player, &recorder);
        browser.model(model, &st);
        light(&browser, &st, i.layer, pressing.record);
        strip.budget(SCREEN_BYTES);
        look.update(strip, model, &mut Plain);
    }
    if recorder.on {
        keep(lsb, &mut recorder, files, &mut browser);
    }
    #[cfg(radio_log)]
    {
        tell(fetch.url.bytes(), &s, &player, tcp, longest);
        // Safety: tell() is over.
        let report = unsafe { REPORT.get() };
        let _ = on_card(lsb, || {
            let _ = files.create("RADIO.LOG", false);
            files.truncate("RADIO.LOG", 0)?;
            files.write("RADIO.LOG", 0, report.bytes())?;
            Ok::<_, Fail>(files.flush()?)
        });
    }
    log!("station: stalls ", s.f.stalls, " fails ", s.f.fails, " short halves ", out::short_halves(), " longest turn us ", longest);
    s.stop(radio, tcp, &mut player);
    small.abort(&mut radio.segments(), 0);
    out::stop();
    if !smk {
        pot::stop();
    }
    if let Err(e) = on_card(lsb, || files.flush()) {
        log!("flush: ", e);
    }
    joined
}

/// Ends a recording, and says where it is.
fn keep(lsb: u32, recorder: &mut Recorder, files: &mut Files, browser: &mut Browser) {
    let said = match on_card(lsb, || recorder.stop(files)) {
        Ok(name) => Line::of("Saved ").put(name.as_str()),
        Err(e) => Line::of(say(e)),
    };
    browser.say(said);
}

/// What does something glows; the station on, a recording and the keys held while typing are lit.
fn light(browser: &Browser, s: &Status, layer: u32, record: u64) {
    if browser.typing() {
        let play = if browser.usable(s).1 { panel::PLAY } else { 0 };
        return textentry::lights(layer, play | panel::back());
    }
    let (moves, play, rec) = browser.usable(s);
    let (prev, next) = panel::prev_next();
    let glow = [(moves, prev | next), (play, panel::PLAY), (rec, record)].into_iter().filter(|x| x.0).fold(0, |a, x| a | x.1);
    let lit = [(s.on, panel::PLAY), (s.recording.is_some(), record)].into_iter().filter(|x| x.0).fold(0, |a, x| a | x.1);
    panel::lights(lit, glow | panel::back());
}
