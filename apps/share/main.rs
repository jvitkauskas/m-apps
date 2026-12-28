// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! Card Share: the card as a network drive over WiFi. It joins the network /WIFI.TXT names (the WiFi app keeps it),
//! then serves the card by SMB2, as a guest: in Finder, Go > Connect to Server, smb://ADDRESS/card. HOME leaves.
//!
//! The parts: the radio and IP layer are the WiFi app's (apps/wifi, with TCP let through), tcp.rs the server's TCP,
//! serve.rs SMB over it, smb.rs the protocol, cardfs.rs the card's files by path, on the kit's (kit/files.rs).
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
#[allow(dead_code)] // (the WiFi app's: scanning, saving the list, ... aren't used here)
#[path = "../wifi/frames.rs"]
mod frames;
#[allow(dead_code)]
#[path = "../wifi/net.rs"]
mod net;
#[allow(dead_code)]
#[path = "../wifi/network.rs"]
mod network;
#[path = "../wifi/sha1hw.rs"]
mod sha1hw;
#[path = "../wifi/wifi_crypto.rs"]
mod wifi_crypto;
#[path = "../wifi/wifi_ip.rs"]
mod wifi_ip;
#[path = "../wifi/wifi_sta.rs"]
mod wifi_sta;
#[allow(dead_code)]
#[path = "../wifi/wifilist.rs"]
mod wifilist;

mod cardfs;
mod look;
mod mdns;
mod serve;
mod smb;
mod tcp;

use bsp::fm1_time;
use core::mem::MaybeUninit;
use cardfs::CardFs;
use kit::board::{KEY_RECOVERY, board_init, board_restore};
use kit::canvas::Hooks;
use kit::fat::files::Files;
use kit::hw::{Reg, bit, sync_cpu};
use kit::platform::{hal_delay_us, hal_timer_clock};
use kit::{Global, app, card, display, log, panel};
use net::{Radio, Segments};

use network::Joined;
use serve::Serve;
use look::{Look, Model, State, Strip};
use tcp::Tcp;
use wifilist::List;

kit::app!(main);

const PORT: u16 = 445;
/// What TCP sends in one segment and offers to take: Ethernet's, as the access point bridges to it.
const MSS: u16 = 1460;
/// The largest IPv4 packet sent.
const IP_MAX: usize = 1500;
/// The screen and the keys, between requests.
const LOOK_EVERY_MS: u32 = 50;
const SPEED_EVERY_MS: u32 = 1000;
/// While data moves, the screen is drawn this often, rather than every look: drawing holds up the network.
const DRAW_MOVING_MS: u32 = 200;
/// Data moved this recently counts as moving.
const MOVING_MS: u32 = 250;
/// The rates data goes out at, fastest first (TXWI word 0s: OFDM 24 Mb/s, CCK 11, CCK 2). On an FM-1 at -68 to -72
/// dBm, 24 Mb/s read at 475 KB/s, 11 at 348, 2 at 93, 1 (before) at 71, and 54 lost so much it was slower than 11. A
/// retry steps down within its kind, but OFDM never down to CCK, so over a poor signal the rate itself steps down.
const RATES: [u32; 3] = [bsp::fm1_wifi::txwi(1, 4), bsp::fm1_wifi::txwi(0, 3), bsp::fm1_wifi::txwi(0, 1)];
/// Losses in a second (TCP's timeouts and fast retransmits: each sends again from the segment lost on, so the count of
/// segments sent again says less) that take the rate down a step.
const LOSSES_SLOWER: u32 = 2;
/// A slower rate is kept until this long has gone by without a loss.
const SLOWER_MS: u32 = 10_000;
/// What the screen may send at a time while serving, so the network isn't kept waiting long.
const SCREEN_BYTES: u32 = 4096;
const SHOW_WHY_MS: u32 = 5000;
/// Between tries to join, when HOME leaves.
const AGAIN_MS: u32 = 3000;
/// No request for this long: what was written is made safe on the card.
const QUIET_MS: u32 = 1000;

static TCP: Global<Tcp> = Global::new(Tcp::new());
static SERVE: Global<Serve> = Global::new(Serve::new());
/// Outside the slot, as STRIP is, and set by main.
// Safety: as STRIP's.
#[unsafe(link_section = ".dma")]
static LIST: Global<MaybeUninit<List>> = Global::new(MaybeUninit::uninit());
/// WIFI.TXT, as read. Outside the slot, as STRIP is.
// Safety: as STRIP's.
#[unsafe(link_section = ".dma")]
static TEXT: Global<[u8; 4096]> = Global::new([0; 4096]);

// ---- the card ----

/// Outside the slot, as STRIP is, and set by main.
// Safety: as STRIP's.
#[unsafe(link_section = ".dma")]
static CARD: Global<MaybeUninit<CardFs>> = Global::new(MaybeUninit::uninit());
/// A computer asked Share to leave (SHARE_TEST=leave: cardfs.rs).
#[cfg(share_leave)]
pub static LEAVE_ASKED: Global<bool> = Global::new(false);

fn card_on(lsb: u32) {
    card::open(lsb);
    card::fast(lsb);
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

/// a * b, out of line: an inlined 64-bit multiply among loads can corrupt a register (felucca-bsp docs/CPU.md).
#[inline(never)]
fn mul64(a: u64, b: u64) -> u64 {
    a.wrapping_mul(b)
}

/// The time as a FILETIME: no clock on the unit, so 2026-12-01 plus the time since the start.
fn filetime(ms: u32) -> u64 {
    134_405_568_000_000_000 + mul64(u64::from(ms), 10_000)
}

// ---- the screen ----

/// Outside the slot, as it's nearly full. Nothing clears it before main, so main does.
// Safety: a NOLOAD section of the slot's linker script, for buffers alone: nothing there is code or the kit's.
#[unsafe(link_section = ".dma")]
static STRIP: Global<Strip> = Global::new(Strip::new());

/// The card and the screen share SPI1: while the card is open, it's let go while a piece is sent.
struct CardOff {
    lsb: u32,
    open: bool,
}

impl Hooks for CardOff {
    fn before(&mut self) {
        if self.open {
            card::close();
        }
    }

    fn after(&mut self) {
        if self.open {
            card_on(self.lsb);
        }
    }
}

/// What's on the screen, if there is one.
struct Screen {
    strip: &'static mut Strip,
    look: Look,
    model: Model,
    on: bool,
    card: CardOff,
}

impl Screen {
    /// ms: the time since the last call, for what moves.
    fn draw(&mut self, ms: u32) {
        if self.on {
            self.look.update(self.strip, &self.model, ms, &mut self.card);
        }
    }

    /// The state, drawn whole.
    fn show(&mut self, state: State) {
        self.model.state = state;
        self.strip.budget(0);
        self.draw(0);
    }

    /// The state for a while, with nothing else going on.
    fn hold(&mut self, state: State, ms: u32) {
        self.show(state);
        for _ in 0..ms / 10 {
            app::feed();
            hal_delay_us(10_000);
        }
    }
}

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

/// SHARE_TEST: numbers, space-separated, as a line at the end of SHARELOG.TXT on the card (made if it isn't there), for
/// runs from the card's launcher, whose log can't be read: after each join, 1, the clock byte << 16 | LSB, whether it
/// failed, its step, the signal + 1000, the radio's start-up figures (Radio::figures) and the supplies found
/// (Radio::power_found); on leaving, 2, the bytes in and out, segments sent again, timeouts, fast retransmits, the
/// data rate's step and its changes.
#[cfg(share_leave)]
fn note(fs: &mut CardFs, lsb: u32, tag: u32, values: &[u32]) {
    let mut line = [0u8; 200];
    let mut at = 0;
    for &v in core::iter::once(&tag).chain(values) {
        let mut d = [0u8; 10];
        let (mut n, mut x) = (0, v);
        loop {
            d[n] = b'0' + (x % 10) as u8;
            n += 1;
            x /= 10;
            if x == 0 {
                break;
            }
        }
        // A number and its space only if they fit before the line's end.
        if at + n + 2 > line.len() {
            break;
        }
        while n > 0 {
            n -= 1;
            line[at] = d[n];
            at += 1;
        }
        line[at] = b' ';
        at += 1;
    }
    line[at] = b'\n';
    card_on(lsb);
    let size = match fs.0.info("SHARELOG.TXT") {
        Ok(i) => Some(i.size),
        Err(kit::fat::files::Fail::NotFound) => fs.0.create("SHARELOG.TXT", false).ok().map(|_| 0),
        Err(_) => None,
    };
    if let Some(size) = size {
        let _ = fs.0.write("SHARELOG.TXT", size, &line[..at + 1]);
        let _ = fs.0.flush();
    }
    card::close();
}

fn run(lsb: u32) -> i32 {
    let board = app::board();
    if board == 0 {
        log!("which board this is isn't known");
        return 1;
    }
    fm1_time::init();
    board_init(board == 2);
    // Safety: each is taken here once, the only reference to it.
    let (tcp, serve, fs, list, text, strip, mut radio) =
        unsafe { (TCP.get(), SERVE.get(), CARD.get(), LIST.get(), TEXT.get(), STRIP.get(), Radio::claim()) };
    strip.forget();
    // (Nothing clears them before main: see STRIP. Written whole before any reference to them.)
    let fs = fs.write(CardFs(Files::new()));
    let list = list.write(List::new());
    let mut screen = Screen {
        strip, look: Look::new(), model: Model::new(board), on: display::init(board), card: CardOff { lsb, open: false },
    };
    screen.show(State::Starting);

    // The card, its files, and WIFI.TXT.
    card::open(lsb);
    let sectors = card::start_card(lsb);
    if sectors == 0 {
        card::close();
        screen.hold(State::NoCard, SHOW_WHY_MS);
        board_restore();
        return 1;
    }
    card::fast(lsb);
    let mounted = fs.0.mount(sectors);
    log!("card: ", sectors / 2048, " MiB, ", mounted.err().unwrap_or("mounted"));
    if mounted.is_err() {
        card::finish();
        card::close();
        screen.hold(State::NotFat, SHOW_WHY_MS);
        board_restore();
        return 1;
    }
    let got = fs.0.read("WIFI.TXT", 0, text).unwrap_or(0);
    list.read(&text[..got]);
    card::close();
    if list.count == 0 {
        card_on(lsb);
        card::finish();
        card::close();
        screen.hold(State::NoNetworks, SHOW_WHY_MS);
        board_restore();
        return 1;
    }
    let net = &list.net[list.in_use.min(list.count - 1)];
    let ssid = net.ssid();
    screen.model.ssid[..ssid.len()].copy_from_slice(ssid);

    // Joined, then served until HOME.
    let mut leave = false;
    while !leave {
        screen.model.step = network::STEP_RADIO;
        screen.show(State::Joining);
        let mut joined = Joined::default();
        // HOME leaves while it joins too, when the panel's tick is off.
        kit::keys::init(board == 2);
        let why = radio.join(ssid, net.pass(), kit::keys::back_held, |step| {
            screen.model.step = step;
            screen.draw(0);
        }, &mut joined);
        #[cfg(share_leave)]
        {
            let f = radio.figures();
            let p = radio.power_found();
            let head = [(CLK_SEL.read() & 255) << 16 | lsb, why.is_some() as u32, joined.step as u32, (joined.rssi as i32 + 1000) as u32];
            let mut all = [0u32; 23];
            all[..4].copy_from_slice(&head);
            all[4..18].copy_from_slice(&f);
            for (a, &b) in all[18..].iter_mut().zip(&p) {
                *a = u32::from(b);
            }
            note(fs, lsb, 1, &all);
        }
        if let Some(why) = why {
            log!("join: ", why);
            if why == network::STOPPED {
                leave = true;
                break;
            }
            screen.model.why = why;
            // Heard, yet not one it can join, or not with this password: trying again won't help.
            if why == network::WRONG_PASSWORD || (joined.step == network::STEP_FINDING && joined.rssi != 0) {
                screen.hold(State::Failed, SHOW_WHY_MS);
                break;
            }
            screen.show(State::Again);
            panel::start(board == 2);
            panel::light_keys(0, KEY_RECOVERY);
            for _ in 0..AGAIN_MS / 10 {
                app::feed();
                hal_delay_us(10_000);
                if panel::board_keys() & KEY_RECOVERY != 0 {
                    leave = true;
                    break;
                }
            }
            panel::stop();
            continue;
        }
        radio.take_tcp();
        let losses = |st: &tcp::Stats| st.timeouts.wrapping_add(st.fast);
        let (mut rate, mut slower_at) = (0usize, 0u32);
        let mut steps = 0u32;
        radio.data_rate(RATES[rate]);
        screen.model.ip = radio.address();
        screen.model.clients = 0;
        screen.show(State::Serving);
        tcp.listen(PORT, MSS, MSS);
        // After listen(), which starts the counts again.
        let mut lost_before = losses(&tcp.st);
        tcp.ip = screen.model.ip;
        tcp.rand = Some(bsp::fm1_ble::rng32);
        // Off while it joins, when the radio is tuned and join() looks at HOME itself.
        panel::start(board == 2);
        panel::light_keys(0, KEY_RECOVERY);
        while panel::board_keys() & KEY_RECOVERY != 0 {
            hal_delay_us(10_000); // (a press that opened this doesn't count as leaving)
        }
        card_on(lsb);
        screen.card.open = true;
        screen.strip.budget(SCREEN_BYTES);
        let (mut looked, mut measured, mut busy_at) = (radio.now_ms(), radio.now_ms(), 0u32);
        // What was counted already: a network joined again goes on from there.
        let (mut in_before, mut out_before) = (tcp.st.bytes_in, tcp.st.bytes_out);
        let mut flushed = true;
        let (served_at, mut announced) = (radio.now_ms(), 0usize);
        let (mut moved_at, mut seen, mut drawn) = (0u32, 0u32, radio.now_ms());
        loop {
            let ms = radio.now_ms();
            let us = tcp.ip;
            radio.serve(16, &mut |segs, src, seg| tcp.rx(segs, ms, src, us, seg), &mut |segs, src, sport, q| {
                let mut b = [0u8; 512];
                let n = mdns::answer(q, us, sport, &mut b);
                if n != 0 {
                    let to = if sport == wifi_ip::MDNS_PORT { (wifi_ip::MDNS_GROUP, sport) } else { (src, sport) };
                    segs.udp(wifi_ip::MDNS_PORT, to.0, to.1, &b[..n]);
                }
            });
            // fm-1.local and the share told to the network a few times after joining (RFC 6762 8.3)
            if announced < 3 && ms.wrapping_sub(served_at) >= [0, 1000, 3000][announced] {
                let mut b = [0u8; 512];
                let n = mdns::announce(us, &mut b);
                radio.segments().udp(wifi_ip::MDNS_PORT, wifi_ip::MDNS_GROUP, wifi_ip::MDNS_PORT, &b[..n]);
                announced += 1;
            }
            let answered = serve.answered;
            serve.poll(tcp, &mut radio.segments(), fs, filetime(ms));
            tcp.poll(&mut radio.segments(), ms);
            let moved = tcp.st.bytes_in.wrapping_add(tcp.st.bytes_out);
            if moved != seen {
                seen = moved;
                moved_at = ms;
            }
            if serve.answered != answered {
                busy_at = ms;
                flushed = false;
            } else if !flushed && ms.wrapping_sub(busy_at) > QUIET_MS {
                smb::Fs::flush(fs);
                flushed = true;
            }
            if ms.wrapping_sub(looked) < LOOK_EVERY_MS {
                continue;
            }
            looked = ms;
            app::feed();
            #[cfg(share_leave)]
            let asked = LEAVE_ASKED.read();
            #[cfg(not(share_leave))]
            let asked = false;
            if asked || panel::board_keys() & KEY_RECOVERY != 0 {
                leave = true;
                break;
            }
            if radio.lost() {
                log!("the access point let us go");
                break;
            }
            let model = &mut screen.model;
            model.clients = (0..tcp::CONNS).filter(|&i| tcp.conn(i) != 0).count() as u32;
            let dt = ms.wrapping_sub(measured);
            if dt >= SPEED_EVERY_MS {
                let lost = losses(&tcp.st).wrapping_sub(lost_before);
                lost_before = losses(&tcp.st);
                let was = rate;
                if lost >= LOSSES_SLOWER && rate + 1 < RATES.len() {
                    rate += 1;
                } else if lost == 0 && rate > 0 && ms.wrapping_sub(slower_at) >= SLOWER_MS {
                    rate -= 1;
                    slower_at = ms;
                }
                // Any loss starts the wait for 10 s without one again.
                if lost > 0 {
                    slower_at = ms;
                }
                if rate != was {
                    steps += 1;
                    radio.data_rate(RATES[rate]);
                    log!("data rate step ", rate, " (", lost, " lost in a second; change ", steps, ")");
                }
                let (read, written) =
                    (tcp.st.bytes_out.wrapping_sub(out_before), tcp.st.bytes_in.wrapping_sub(in_before));
                (model.read_kbs, model.write_kbs) = (read / dt, written / dt);
                // The bytes short of a KB are counted next time.
                model.read_kb += read / 1024;
                model.written_kb += written / 1024;
                out_before = out_before.wrapping_add(read / 1024 * 1024);
                in_before = in_before.wrapping_add(written / 1024 * 1024);
                measured = ms;
            }
            if ms.wrapping_sub(moved_at) < MOVING_MS && ms.wrapping_sub(drawn) < DRAW_MOVING_MS {
                continue;
            }
            screen.draw(ms.wrapping_sub(drawn));
            drawn = ms;
        }
        panel::stop();
        tcp.reset_all(&mut radio.segments());
        smb::Fs::flush(fs);
        card::close();
        screen.card.open = false;
        let st = tcp.st;
        #[cfg(share_leave)]
        note(fs, lsb, 2, &[st.bytes_in, st.bytes_out, st.retransmits, st.timeouts, st.fast, rate as u32, steps]);
        log!("served: in ", st.bytes_in, " B, out ", st.bytes_out, " B, ", serve.answered, " requests, ",
            st.retransmits, " resent, ", st.timeouts, " timeouts, ", serve.refused, " refused, ", st.evicted, " pushed out");
        tcp.forget_all();
    }
    if leave {
        screen.show(State::Leaving);
    }
    radio.off();
    card_on(lsb);
    card::finish();
    card::close();
    board_restore();
    0
}
