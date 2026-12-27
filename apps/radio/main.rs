// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! Radio: a station's MP3 stream over WiFi, by http or https. It joins the network /WIFI.TXT names (the WiFi app keeps
//! it). This is the first step, to see whether it all runs together: a few stations, and figures in place of a look. It
//! leaves the figures in /RADIO.LOG on the card.
//!
//! The parts: the radio and IP layer are the WiFi app's, tcp.rs Card Share's, the decoder and the sound's ring MP3
//! Player's; dns.rs, http.rs, tls.rs (BearSSL) and fetch.rs get the stream, and play.rs plays it.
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
mod dns;
mod fetch;
#[allow(dead_code)] // (the WiFi app's: scanning, saving the list, ... aren't used here)
#[path = "../wifi/frames.rs"]
mod frames;
mod http;
#[path = "../mp3/minimp3.rs"]
mod minimp3;
#[allow(dead_code)]
#[path = "../wifi/net.rs"]
mod net;
#[allow(dead_code)]
#[path = "../wifi/network.rs"]
mod network;
mod play;
#[path = "../wifi/sha1hw.rs"]
mod sha1hw;
#[path = "../mp3/sound.rs"]
mod sound;
#[allow(dead_code)] // (Card Share's: it takes connections, this opens them)
#[path = "../share/tcp.rs"]
mod tcp;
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

use bsp::fm1_ble::rng32;
use bsp::fm1_time::{self, TICKS_PER_US, ticks};
use core::mem::MaybeUninit;
use fetch::{Fetch, Phase, Pipe};
use http::Text;
use kit::board::{KEY_NEXT, KEY_PREV, KEY_RECOVERY, KEY_SELECT, board_init, board_restore};
use kit::fat::files::{Fail, Files};
use kit::hw::{Reg, bit, sync_cpu};
use kit::platform::{hal_delay_us, hal_timer_clock};
use kit::{Global, app, audio, card, display, log, panel, pot};
use minimp3::{MAX_SAMPLES_PER_FRAME, Mp3Dec};
use net::{Radio, Segments};
use network::Joined;
use play::{INPUT, Player};
use sound::{RING, Sound};
use tls::Tls;
use wifilist::List;

kit::app!(main);

const STATIONS: [(&str, &str); 5] = [
    ("SOMA HTTP 128", "http://ice1.somafm.com/groovesalad-128-mp3"),
    ("SOMA HTTPS 128", "https://ice1.somafm.com/groovesalad-128-mp3"),
    ("WALM HTTPS 224", "https://icecast.walmradio.com:8443/classic"),
    ("EXOSFERA HTTPS 128", "https://stream.exosferaradio.com/listen/exosfera/radio.mp3"),
    ("NPO 2 HTTP 192", "http://icecast.omroep.nl/radio2-bb-mp3"),
];
/// RADIO_TEST=auto: how long each station is given.
const AUTO_MS: u32 = 25_000;

type Tcp = tcp::Tcp<1, 32768, 2048>;
const MSS: u16 = 1460;
const IP_MAX: usize = 1500;
const DNS_PORT: u16 = 53;
const DNS_FROM: u16 = 49_153;
/// CCK 11 Mb/s, for what little goes out.
const RATE: u32 = bsp::fm1_wifi::txwi(0, 3);
/// A station starts, or starts again after running dry, with this much waiting, or this long after the first of it.
const START_BYTES: usize = 24 * 1024;
const START_MS: u32 = 2000;
const ASK_MS: u32 = 1000;
const ASKS: u32 = 6;
const CONNECT_MS: u32 = 10_000;
const ANSWER_MS: u32 = 15_000;
const SILENT_MS: u32 = 8000;
const AGAIN_MS: u32 = 3000;
const REDIRECTS: u32 = 5;
const KEYS_EVERY_MS: u32 = 20;
const SHOW_EVERY_MS: u32 = 500;
const SHOW_WHY_MS: u32 = 5000;

static TCP: Global<Tcp> = Global::new(Tcp::new());
static FETCH: Global<Fetch> = Global::new(Fetch::new());
static DECODER: Global<Mp3Dec> = Global::new(Mp3Dec::new());
static PCM: Global<[i16; MAX_SAMPLES_PER_FRAME]> = Global::new([0; MAX_SAMPLES_PER_FRAME]);
static INPUT_BUFFER: Global<[u8; INPUT]> = Global::new([0; INPUT]);
static RING_BUFFER: Global<[[i16; 2]; RING as usize]> = Global::new([[0; 2]; RING as usize]);
static REPORT: Global<Report> = Global::new(Text::new());
// Below the slot, to keep it for the rest. Nothing clears these before main: each is written before it's read.
// Safety: a NOLOAD section of the slot's linker script, for buffers alone: nothing there is code or the kit's.
#[unsafe(link_section = ".dma")]
static RECORD: Global<[u8; tls::BUFFER]> = Global::new([0; tls::BUFFER]);
// Safety: as RECORD's.
#[unsafe(link_section = ".dma")]
static LIST: Global<MaybeUninit<List>> = Global::new(MaybeUninit::uninit());
// Safety: as RECORD's.
#[unsafe(link_section = ".dma")]
static TEXT: Global<[u8; 4096]> = Global::new([0; 4096]);
// Safety: as RECORD's.
#[unsafe(link_section = ".dma")]
static FILES: Global<MaybeUninit<Files>> = Global::new(MaybeUninit::uninit());

type Report = Text<3072>;

fn number<const N: usize>(t: &mut Text<N>, before: &str, v: u32) {
    t.add(before.as_bytes());
    let (mut d, mut n, mut v) = ([0u8; 10], 10, v);
    loop {
        n -= 1;
        d[n] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    t.add(&d[n..]);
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

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Stopped,
    /// Its address is asked for.
    Naming,
    Connecting,
    Fetching,
    /// Failed: tried again after a while.
    Again,
}

/// How a station did.
#[derive(Default)]
struct Figures {
    connect_ms: u32,
    secure_ms: u32,
    sound_ms: u32,
    /// Times it ran dry.
    stalls: u32,
    tries: u32,
    /// The time played, in ms and what's over in us, and the part of it spent decoding (and opening records).
    playing_ms: u32,
    playing_us: u32,
    decode_us: u32,
}

/// The time between looks at the sound: its hardware plays an old half again if it's late with a new one, and says nothing.
struct Pumped {
    at: u32,
    longest_us: u32,
    late: u32,
}

/// A half's time, less a little.
const HALF_US: u32 = 25_500;

fn pump(sound: &mut Sound, p: &mut Pumped) {
    let us = us_since(p.at);
    p.at = ticks();
    if !sound.muted {
        p.longest_us = p.longest_us.max(us);
        p.late += u32::from(us > HALF_US);
    }
    sound.pump(true);
}

struct Station {
    which: usize,
    step: Step,
    /// When this step began, and when the last bytes came.
    at: u32,
    heard: u32,
    bytes: u32,
    asks: u32,
    redirects: u32,
    question: u16,
    ip: Option<u32>,
    local: u16,
    began: u32,
    why: &'static str,
    /// Waiting for enough to start on, since the first of it came.
    filling: Option<u32>,
    f: Figures,
}

impl Station {
    fn fail(&mut self, now: u32, why: &'static str) {
        log!(STATIONS[self.which].0, ": ", why);
        (self.why, self.step, self.at) = (why, Step::Again, now);
        self.f.tries += 1;
    }

    /// Asks for the address of the fetch's host.
    fn name(&mut self, now: u32, fetch: &Fetch) {
        (self.step, self.at, self.asks) = (Step::Naming, now, 0);
        self.question = rng32() as u16;
        self.ip = http::split(fetch.url.bytes()).and_then(|u| dns::literal(u.host));
    }
}

fn say(station: &Station, fetch: &Fetch) -> &'static str {
    match station.step {
        Step::Stopped => "STOPPED",
        Step::Naming => "FINDING",
        Step::Connecting => "CONNECTING",
        Step::Again => station.why,
        Step::Fetching => match fetch.phase {
            Phase::Securing => "SECURING",
            Phase::Asking | Phase::Waiting => "ASKING",
            Phase::Playing if station.filling.is_some() => "BUFFERING",
            _ => "PLAYING",
        },
    }
}

/// The screen's rows, sent as they change, one at a time.
struct Rows {
    shown: [[u8; 20]; 15],
    want: [[u8; 20]; 15],
    colour: [u16; 15],
}

impl Rows {
    fn set(&mut self, row: usize, colour: u16, text: &[u8]) {
        let mut r = [b' '; 20];
        let n = text.len().min(20);
        r[..n].copy_from_slice(&text[..n]);
        self.want[row] = r;
        self.colour[row] = colour;
    }
    /// True while there's more.
    fn send(&mut self) -> bool {
        let Some(row) = (0..15).find(|&r| self.shown[r] != self.want[r]) else { return false };
        self.shown[row] = self.want[row];
        display::line(row as u32, self.colour[row], &self.want[row]);
        true
    }
}

const WHITE: u16 = 0xffff;
const GREY: u16 = 0x9cd3;
const YELLOW: u16 = 0xffe0;

fn main(lsb_mhz: u32) -> i32 {
    let clock_byte = CLK_SEL.read() & 255;
    let lsb = if clock_byte == 6 {
        clock_set(2);
        hal_timer_clock(53);
        53
    } else {
        lsb_mhz
    };
    let r = run(lsb);
    if clock_byte == 6 {
        clock_set(6);
        hal_timer_clock(lsb_mhz);
    }
    r
}

fn stop_with(rows: &mut Rows, why: &str) -> i32 {
    log!(why);
    rows.set(4, YELLOW, why.as_bytes());
    while rows.send() {}
    for _ in 0..SHOW_WHY_MS / 10 {
        app::feed();
        hal_delay_us(10_000);
    }
    board_restore();
    1
}

/// The report, over the last one's.
fn keep(files: &mut Files, report: &Report) -> Result<(), Fail> {
    match files.create("RADIO.LOG", false) {
        Ok(()) | Err(Fail::Exists) => {}
        Err(e) => return Err(e),
    }
    files.truncate("RADIO.LOG", 0)?;
    files.write("RADIO.LOG", 0, report.bytes())?;
    files.flush()?;
    Ok(())
}

fn run(lsb: u32) -> i32 {
    let board = app::board();
    if board == 0 {
        log!("which board this is isn't known");
        return 1;
    }
    fm1_time::init();
    board_init(board == 2);
    display::init(board);
    // Safety: each is taken here once, the only reference to it; those not cleared before main are written whole first.
    let (tcp, fetch, report, record, list, text, files, mut radio) = unsafe {
        (TCP.get(), FETCH.get(), REPORT.get(), RECORD.get(), LIST.get(), TEXT.get(), FILES.get(), Radio::claim())
    };
    let list = list.write(List::new());
    let files = files.write(Files::new());
    // Safety: once.
    let mut tls = unsafe { Tls::claim(record) };
    let mut rows = Rows { shown: [[0; 20]; 15], want: [[b' '; 20]; 15], colour: [WHITE; 15] };
    rows.set(0, WHITE, b"RADIO TEST");

    card::open(lsb);
    let sectors = card::start_card(lsb);
    card::fast(lsb);
    let mounted = sectors != 0 && files.mount(sectors).is_ok();
    let got = if mounted { files.read("WIFI.TXT", 0, text).unwrap_or(0) } else { 0 };
    list.read(&text[..got]);
    if sectors != 0 && (!mounted || list.count == 0) {
        card::finish();
    }
    card::close();
    if !mounted {
        return stop_with(&mut rows, "CAN'T READ THE CARD");
    }
    if list.count == 0 {
        return stop_with(&mut rows, "NO WIFI.TXT");
    }

    let network = &list.net[list.in_use.min(list.count - 1)];
    rows.set(2, GREY, b"JOINING WIFI");
    rows.set(14, GREY, if board == 2 { b"SEQ REC EXIT" } else { b"HOME EXIT" });
    while rows.send() {}
    let mut joined = Joined::default();
    let why = radio.join(network.ssid(), network.pass(), |_| {}, &mut joined);
    let r = if let Some(why) = why {
        report.add(b"join: ");
        report.add(why.as_bytes());
        report.add(b"\n");
        rows.set(2, YELLOW, why.as_bytes());
        while rows.send() {}
        for _ in 0..SHOW_WHY_MS / 10 {
            app::feed();
            hal_delay_us(10_000);
        }
        1
    } else {
        number(report, "joined, ms ", joined.ms);
        number(report, ", signal -", u32::from(joined.rssi.unsigned_abs()));
        number(report, " dBm, LSB ", lsb);
        number(report, ", clock ", CLK_SEL.read() & 255);
        report.add(b"\n");
        listen(board, &mut radio, tcp, fetch, &mut tls, &mut rows, report);
        0
    };
    radio.off();
    log!(report.bytes());
    card::open(lsb);
    card::fast(lsb);
    if keep(files, report).is_err() {
        log!("RADIO.LOG not written");
    }
    card::finish();
    card::close();
    board_restore();
    r
}

/// A line about how a station did.
fn tell(report: &mut Report, s: &Station, player: &Player, tcp: &Tcp, pumped: &Pumped) {
    report.add(STATIONS[s.which].0.as_bytes());
    number(report, ": connect ms ", s.f.connect_ms);
    number(report, ", secure ms ", s.f.secure_ms);
    number(report, ", sound ms ", s.f.sound_ms);
    number(report, ", played s ", s.f.playing_ms / 1000);
    number(report, ", stalls ", s.f.stalls);
    number(report, ", short halves ", player.sound.short_halves);
    number(report, ", kbps ", player.kbps);
    number(report, ", hz ", player.hz());
    // Decoding, in thousandths of the time played.
    number(report, ", decode/1000 ", s.f.decode_us.checked_div(s.f.playing_ms).unwrap_or(0));
    number(report, ", late ", pumped.late);
    number(report, ", longest wait us ", pumped.longest_us);
    number(report, ", KB in ", tcp.st.bytes_in / 1024);
    number(report, ", out of order ", tcp.st.held + tcp.st.dropped_order);
    number(report, ", bad sums ", tcp.st.bad_sum);
    number(report, ", skipped B ", player.skipped);
    number(report, ", fails ", s.f.tries);
    if !s.why.is_empty() {
        report.add(b", last: ");
        report.add(s.why.as_bytes());
    }
    report.add(b"\n");
}

fn us_since(t: u32) -> u32 {
    ticks().wrapping_sub(t) / TICKS_PER_US
}

#[allow(clippy::too_many_arguments)]
fn listen(
    board: u32, radio: &mut Radio, tcp: &mut Tcp, fetch: &mut Fetch, tls: &mut Tls, rows: &mut Rows, report: &mut Report,
) {
    radio.take_client(DNS_FROM);
    radio.data_rate(RATE);
    let auto = cfg!(radio_auto);
    let knob = board == 1 && !auto;
    // Safety: each is taken here once.
    let (decoder, pcm, input, ring) = unsafe { (DECODER.get(), PCM.get(), INPUT_BUFFER.get(), RING_BUFFER.get()) };
    // The silent test's volume is 0, with no knob read to change it.
    let gain = (knob || auto).then_some(0);
    let sound =
        Sound { audio: audio::start(), ring, head: 0, tail: 0, muted: true, primed: false, short_halves: 0, gain };
    let mut player = Player::new(sound, decoder, pcm, input);
    if knob {
        pot::start();
    }
    panel::start(board == 2);
    panel::board_pressed(); // (the press that opened this)

    tcp.listen(0, MSS, MSS);
    tcp.ip = radio.address();
    tcp.rand = Some(rng32);
    let gateway_or_dns = radio.dns();
    let mut s = Station {
        which: 0, step: Step::Stopped, at: 0, heard: 0, bytes: 0, asks: 0, redirects: 0, question: 0, ip: None,
        local: 49_200 + (rng32() % 8000) as u16, began: 0, why: "", filling: None, f: Figures::default(),
    };
    // Which station to start, once the loop comes round.
    let mut go = Some(0usize);
    let start = radio.now_ms();
    let (mut keyed, mut shown, mut turned) = (start, start.wrapping_sub(SHOW_EVERY_MS), ticks());
    let mut pumped = Pumped { at: ticks(), longest_us: 0, late: 0 };
    loop {
        let now = radio.now_ms();
        let gap = us_since(turned);
        turned = ticks();
        if s.step == Step::Fetching && fetch.phase == Phase::Playing && s.filling.is_none() {
            let us = s.f.playing_us + gap;
            s.f.playing_ms += us / 1000;
            s.f.playing_us = us % 1000;
        }

        if let Some(which) = go.take() {
            tcp.abort(&mut radio.segments(), 0);
            tcp.st = tcp::Stats::default();
            player.clear();
            (player.sound.muted, player.sound.short_halves) = (true, 0);
            (s.which, s.redirects, s.why, s.filling, s.began, s.f) = (which, 0, "", None, now, Figures::default());
            (pumped.longest_us, pumped.late) = (0, 0);
            fetch.url.set(STATIONS[which].1.as_bytes());
            s.name(now, fetch);
        }

        // What came, and what's owed.
        let us = tcp.ip;
        let (question, mut found) = (s.question, None);
        radio.serve(16, &mut |segs, src, seg| tcp.rx(segs, now, src, us, seg), &mut |_, _, sport, m| {
            if sport == DNS_PORT {
                found = found.or(dns::answer(question, m));
            }
        });
        pump(&mut player.sound, &mut pumped);
        tcp.poll(&mut radio.segments(), now);
        if tcp.st.bytes_in != s.bytes {
            (s.bytes, s.heard) = (tcp.st.bytes_in, now);
        }

        match s.step {
            Step::Stopped => {}
            Step::Naming => {
                match found {
                    Some(Some(ip)) => s.ip = Some(ip),
                    Some(None) => s.fail(now, "NO SUCH STATION"),
                    None => {}
                }
                let due = now.wrapping_sub(s.at) >= s.asks * ASK_MS;
                if s.step != Step::Naming {
                } else if let Some(ip) = s.ip {
                    // The way there first, asked for once a second.
                    if radio.way(ip) {
                        s.local = if s.local >= 60_000 { 49_200 } else { s.local + 1 };
                        let port = http::split(fetch.url.bytes()).map_or(80, |u| u.port);
                        tcp.connect(&mut radio.segments(), 0, s.local, ip, port, now);
                        (s.step, s.at) = (Step::Connecting, now);
                    } else if due {
                        s.asks += 1;
                        if s.asks > ASKS {
                            s.fail(now, "NO WAY OUT");
                        }
                        hal_delay_us(5000);
                    }
                } else if due {
                    s.asks += 1;
                    let mut b = [0u8; 300];
                    let n = http::split(fetch.url.bytes()).and_then(|u| dns::ask(s.question, u.host, &mut b));
                    match n {
                        _ if s.asks > ASKS => s.fail(now, "NAME NOT FOUND"),
                        None => s.fail(now, "NOT AN ADDRESS"),
                        Some(n) => {
                            if radio.way(gateway_or_dns) {
                                radio.segments().udp(DNS_FROM, gateway_or_dns, DNS_PORT, &b[..n]);
                            } else {
                                // Asked for just now: the question goes next time round, soon.
                                s.at = now.wrapping_sub(s.asks * ASK_MS - 100);
                            }
                        }
                    }
                }
            }
            Step::Connecting => {
                if tcp.conn(0) != 0 {
                    s.f.connect_ms = now.wrapping_sub(s.began);
                    let mut seed = [0u8; 32];
                    for b in seed.chunks_exact_mut(4) {
                        b.copy_from_slice(&(rng32() ^ ticks()).to_le_bytes());
                    }
                    fetch.start(tls, &seed);
                    (s.step, s.at, s.heard) = (Step::Fetching, now, now);
                } else if tcp.closed(0) || now.wrapping_sub(s.at) > CONNECT_MS {
                    s.fail(now, "NO CONNECTION");
                }
            }
            Step::Fetching => {
                let was = fetch.phase;
                fetch.turn(tcp, tls);
                if was == Phase::Securing && fetch.phase != was {
                    s.f.secure_ms = radio.now_ms().wrapping_sub(s.at);
                }
                match fetch.phase {
                    Phase::Failed(why) => {
                        if fetch.tls_error != 0 {
                            log!("TLS error ", fetch.tls_error);
                        }
                        s.fail(now, why);
                    }
                    Phase::Elsewhere => {
                        tcp.abort(&mut radio.segments(), 0);
                        s.redirects += 1;
                        if s.redirects > REDIRECTS {
                            s.fail(now, "TOO MANY REDIRECTS");
                        } else {
                            s.name(now, fetch);
                        }
                    }
                    Phase::Playing => {
                        if was != Phase::Playing {
                            s.filling = Some(now);
                        }
                        let waiting = tcp.avail(0);
                        if let Some(since) = s.filling {
                            if waiting >= START_BYTES || waiting != 0 && now.wrapping_sub(since) >= START_MS {
                                s.filling = None;
                                player.sound.muted = false;
                                if s.f.sound_ms == 0 {
                                    s.f.sound_ms = now.wrapping_sub(s.began);
                                }
                            }
                        }
                        if s.filling.is_none() {
                            let t = ticks();
                            let more = player.turn(&mut |b, sound| fetch.sound(tcp, tls, b, &mut || pump(sound, &mut pumped)));
                            s.f.decode_us = s.f.decode_us.wrapping_add(us_since(t));
                            if !more && player.sound.level() < audio::HALF_FRAMES as u32 {
                                if fetch.ended(tcp, tls) {
                                    s.fail(now, "THE STREAM ENDED");
                                } else {
                                    // Dry: quiet until there's enough again.
                                    s.f.stalls += 1;
                                    s.filling = Some(now);
                                    (player.sound.muted, player.sound.primed) = (true, false);
                                }
                            }
                        }
                    }
                    _ if now.wrapping_sub(s.at) > ANSWER_MS => s.fail(now, "NO ANSWER"),
                    _ => {}
                }
                if s.step == Step::Fetching && fetch.phase == Phase::Playing && now.wrapping_sub(s.heard) > SILENT_MS {
                    s.fail(now, "IT WENT QUIET");
                }
            }
            Step::Again => {
                player.sound.muted = true;
                if now.wrapping_sub(s.at) > AGAIN_MS {
                    // What it did so far is kept.
                    tcp.abort(&mut radio.segments(), 0);
                    player.clear();
                    (s.redirects, s.filling) = (0, None);
                    fetch.url.set(STATIONS[s.which].1.as_bytes());
                    s.name(now, fetch);
                }
            }
        }
        pump(&mut player.sound, &mut pumped);

        if radio.lost() {
            log!("the access point let us go");
            report.add(b"the access point let us go\n");
            tell(report, &s, &player, tcp, &pumped);
            break;
        }
        if now.wrapping_sub(keyed) < KEYS_EVERY_MS {
            continue;
        }
        keyed = now;
        app::feed();
        let mut keys = panel::board_pressed();
        if auto && now.wrapping_sub(s.began) > AUTO_MS {
            keys = if s.which + 1 == STATIONS.len() { KEY_RECOVERY } else { KEY_NEXT };
        }
        if keys != 0 && s.step != Step::Stopped {
            tell(report, &s, &player, tcp, &pumped);
        }
        if keys & KEY_RECOVERY != 0 {
            break;
        } else if keys & KEY_NEXT != 0 {
            go = Some((s.which + 1) % STATIONS.len());
        } else if keys & KEY_PREV != 0 {
            go = Some((s.which + STATIONS.len() - 1) % STATIONS.len());
        } else if keys & KEY_SELECT != 0 {
            if s.step == Step::Stopped {
                go = Some(s.which);
            } else {
                tcp.abort(&mut radio.segments(), 0);
                player.sound.muted = true;
                s.step = Step::Stopped;
            }
        }
        let on = s.step != Step::Stopped;
        panel::light_keys(if on { KEY_SELECT } else { 0 }, KEY_PREV | KEY_NEXT | KEY_SELECT | KEY_RECOVERY);
        if rows.send() || now.wrapping_sub(shown) < SHOW_EVERY_MS {
            continue;
        }
        shown = now;
        rows.set(0, WHITE, STATIONS[s.which].0.as_bytes());
        rows.set(2, YELLOW, say(&s, fetch).as_bytes());
        let title = fetch.titles.title.bytes();
        for i in 0..3 {
            rows.set(4 + i, WHITE, title.get(20 * i..).unwrap_or(&[]));
        }
        let mut line = |row: usize, name: &str, v: u32| {
            let mut t = Text::<20>::new();
            number(&mut t, name, v);
            rows.set(row, GREY, t.bytes());
        };
        line(8, "KBPS ", player.kbps);
        line(9, "WAITING KB ", tcp.avail(0) as u32 / 1024);
        line(10, "STALLS ", s.f.stalls);
        line(11, "SHORT HALVES ", player.sound.short_halves);
        line(12, "DECODE/1000 ", s.f.decode_us.checked_div(s.f.playing_ms).unwrap_or(0));
        line(13, "LATE ", pumped.late);
    }
    tcp.abort(&mut radio.segments(), 0);
    panel::stop();
    if knob {
        pot::stop();
    }
    // Silence in both halves first, so that stopping doesn't leave the DAC holding a sample.
    player.sound.muted = true;
    for _ in 0..2 {
        while player.sound.audio.as_mut().is_some_and(|a| a.free_half().is_none()) {}
        player.sound.pump(false);
    }
    if let Some(a) = player.sound.audio.take() {
        a.stop();
    }
}
