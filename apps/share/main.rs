// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! Card Share: the card as a network drive over WiFi. It joins the network /WIFI.TXT names (the WiFi app keeps it),
//! then serves the card by SMB2, as a guest: in Finder, Go > Connect to Server, smb://ADDRESS/card. REC leaves.
//!
//! The parts: the radio and IP layer are the WiFi app's (apps/wifi, with TCP let through), tcp.rs the server's TCP,
//! serve.rs SMB over it, smb.rs the protocol, cardfs.rs and c/share_fs.c the card's files by path, on FatFs (c/fatfs,
//! ChaN's), whose disk is kit::card (below).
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
use kit::board::{KEY_RECOVERY, board_init, board_keys, board_restore};
use kit::canvas::Hooks;
use kit::hw::{Reg, bit, sync_cpu};
use kit::platform::{hal_delay_us, hal_timer_clock};
use kit::{Aligned, Global, app, card, display, log};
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
/// What the screen may send at a time while serving, so the network isn't kept waiting long.
const SCREEN_BYTES: u32 = 4096;
const SHOW_WHY_MS: u32 = 5000;
/// Between tries to join, when REC leaves.
const AGAIN_MS: u32 = 3000;
/// No request for this long: what was written is made safe on the card.
const QUIET_MS: u32 = 1000;

static TCP: Global<Tcp> = Global::new(Tcp::new());
static SERVE: Global<Serve> = Global::new(Serve::new());
static LIST: Global<List> = Global::new(List::new());
/// WIFI.TXT, as read. Outside the slot, as STRIP is.
// Safety: as STRIP's.
#[unsafe(link_section = ".dma")]
static TEXT: Global<[u8; 4096]> = Global::new([0; 4096]);

// ---- the card, as FatFs's disk ----

static BOUNCE: Global<Aligned<512>> = Global::new(Aligned([0; 512]));

/// FatFs's disk: the card, started already (card::start_card) and open while FatFs runs.
#[unsafe(no_mangle)]
pub extern "C" fn disk_initialize(_drive: u8) -> u8 {
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn disk_status(_drive: u8) -> u8 {
    0
}
/// # Safety
/// FatFs gives a buffer of count sectors.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disk_read(_drive: u8, buff: *mut u8, sector: u32, count: u32) -> i32 {
    for k in 0..count {
        // Safety: FatFs's buffer has count sectors; the bounce buffer is only used here, one call at a time.
        unsafe {
            let p = buff.add(k as usize * 512);
            if p as usize & 3 == 0 {
                if !card::read(sector + k, &mut *(p as *mut [u8; 512])) {
                    return 1;
                }
            } else {
                let b = &mut BOUNCE.get().0;
                if !card::read(sector + k, b) {
                    return 1;
                }
                core::ptr::copy_nonoverlapping(b.as_ptr(), p, 512);
            }
        }
    }
    0
}
/// # Safety
/// FatFs gives a buffer of count sectors.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disk_write(_drive: u8, buff: *const u8, sector: u32, count: u32) -> i32 {
    for k in 0..count {
        // Safety: as disk_read.
        unsafe {
            let p = buff.add(k as usize * 512);
            let ok = if p as usize & 3 == 0 {
                card::write(sector + k, &*(p as *const [u8; 512]))
            } else {
                let b = &mut BOUNCE.get().0;
                core::ptr::copy_nonoverlapping(p, b.as_mut_ptr(), 512);
                card::write(sector + k, b)
            };
            if !ok {
                return 1;
            }
        }
        app::feed();
    }
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn disk_ioctl(_drive: u8, _cmd: u8, _buff: *mut u8) -> i32 {
    0
}

unsafe extern "C" {
    fn sf_mount() -> i32;
    fn sf_unmount();
    fn sf_read(path: *const u8, off: u32, to: *mut u8, n: u32, got: *mut u32) -> i32;
}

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

fn run(lsb: u32) -> i32 {
    let board = app::board();
    if board == 0 {
        log!("which board this is isn't known");
        return 1;
    }
    fm1_time::init();
    board_init(board == 2);
    // Safety: each is taken here once, the only reference to it.
    let (tcp, serve, list, text, strip, mut radio) =
        unsafe { (TCP.get(), SERVE.get(), LIST.get(), TEXT.get(), STRIP.get(), Radio::claim()) };
    strip.forget();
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
    let m = unsafe { sf_mount() };
    log!("card: ", sectors / 2048, " MiB, FatFs mount ", m);
    if m != 0 {
        card::finish();
        card::close();
        screen.hold(State::NotFat, SHOW_WHY_MS);
        board_restore();
        return 1;
    }
    let mut got = 0u32;
    let r = unsafe { sf_read(c"WIFI.TXT".as_ptr().cast(), 0, text.as_mut_ptr(), text.len() as u32, &mut got) };
    list.read(&text[..if r == 0 { got as usize } else { 0 }]);
    card::close();
    if list.count == 0 {
        card_on(lsb);
        unsafe { sf_unmount() };
        card::finish();
        card::close();
        screen.hold(State::NoNetworks, SHOW_WHY_MS);
        board_restore();
        return 1;
    }
    let net = &list.net[list.in_use.min(list.count - 1)];
    let ssid = net.ssid();
    screen.model.ssid[..ssid.len()].copy_from_slice(ssid);

    // Joined, then served until REC.
    let mut leave = false;
    while !leave {
        screen.model.step = network::STEP_RADIO;
        screen.show(State::Joining);
        let mut joined = Joined::default();
        let why = radio.join(ssid, net.pass(), |step| {
            screen.model.step = step;
            screen.draw(0);
        }, &mut joined);
        if let Some(why) = why {
            log!("join: ", why);
            screen.model.why = why;
            // Heard, yet not one it can join, or not with this password: trying again won't help.
            if why == network::WRONG_PASSWORD || (joined.step == network::STEP_FINDING && joined.rssi != 0) {
                screen.hold(State::Failed, SHOW_WHY_MS);
                break;
            }
            screen.show(State::Again);
            for _ in 0..AGAIN_MS / 10 {
                app::feed();
                hal_delay_us(10_000);
                if board_keys() & KEY_RECOVERY != 0 {
                    leave = true;
                    break;
                }
            }
            continue;
        }
        radio.take_tcp();
        screen.model.ip = radio.address();
        screen.model.clients = 0;
        screen.show(State::Serving);
        tcp.listen(PORT, MSS, MSS);
        tcp.ip = screen.model.ip;
        tcp.rand = Some(bsp::fm1_ble::rng32);
        while board_keys() & KEY_RECOVERY != 0 {
            hal_delay_us(10_000); // (a press that opened this doesn't count as leaving)
        }
        card_on(lsb);
        screen.card.open = true;
        screen.strip.budget(SCREEN_BYTES);
        let mut fs = cardfs::CardFs;
        let (mut looked, mut measured, mut busy_at) = (radio.now_ms(), radio.now_ms(), 0u32);
        // What was counted already: a network joined again goes on from there.
        let (mut in_before, mut out_before) = (tcp.st.bytes_in, tcp.st.bytes_out);
        let mut flushed = true;
        let (served_at, mut announced) = (radio.now_ms(), 0usize);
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
            serve.poll(tcp, &mut radio.segments(), &mut fs, filetime(ms));
            tcp.poll(&mut radio.segments(), ms);
            if serve.answered != answered {
                busy_at = ms;
                flushed = false;
            } else if !flushed && ms.wrapping_sub(busy_at) > QUIET_MS {
                smb::Fs::flush(&mut fs);
                flushed = true;
            }
            if ms.wrapping_sub(looked) < LOOK_EVERY_MS {
                continue;
            }
            let since = ms.wrapping_sub(looked);
            looked = ms;
            app::feed();
            if board_keys() & KEY_RECOVERY != 0 {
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
            screen.draw(since);
        }
        tcp.reset_all(&mut radio.segments());
        smb::Fs::flush(&mut fs);
        card::close();
        screen.card.open = false;
        let st = tcp.st;
        log!("served: in ", st.bytes_in, " B, out ", st.bytes_out, " B, ", serve.answered, " requests, ",
            st.retransmits, " resent, ", st.timeouts, " timeouts, ", serve.refused, " refused, ", st.evicted, " pushed out");
        tcp.forget_all();
    }
    if leave {
        screen.show(State::Leaving);
    }
    radio.off();
    card_on(lsb);
    unsafe { sf_unmount() }; // (the file kept open is closed: it may write)
    card::finish();
    card::close();
    board_restore();
    0
}
