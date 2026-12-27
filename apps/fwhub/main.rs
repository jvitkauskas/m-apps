// SPDX-License-Identifier: MIT
//! Standalone FM-1 downloader. This app never erases or programs firmware flash.
#![no_std]
#![cfg_attr(
    target_arch = "pi32v2",
    feature(asm_experimental_arch, optimize_attribute)
)]
#[allow(dead_code)]
mod catalog;
#[allow(dead_code)]
mod http;
mod json;
#[allow(dead_code)]
mod library;
#[allow(dead_code)]
mod model;
#[allow(dead_code)]
mod netstack;
#[allow(dead_code)]
mod seam;
#[allow(dead_code)]
mod sha256;
#[allow(dead_code)]
mod storage;
mod time;
mod tls;
mod ui;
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
mod confirm;
mod custom;
#[allow(dead_code)]
#[path = "../wifi/frames.rs"]
mod frames;
#[allow(dead_code)]
#[path = "custom_import.rs"]
mod import;
#[allow(dead_code)]
#[path = "../wifi/net.rs"]
mod net;
#[allow(dead_code)]
#[path = "../wifi/network.rs"]
mod network;
#[allow(dead_code)]
#[path = "custom_receiver.rs"]
mod receiver;
#[allow(dead_code)]
#[path = "custom_request.rs"]
mod request;
#[path = "../wifi/sha1hw.rs"]
mod sha1hw;
#[allow(dead_code)]
#[path = "../slots/slotfile.rs"]
mod slotfile;
#[path = "../wifi/wifi_crypto.rs"]
mod wifi_crypto;
#[path = "../wifi/wifi_ip.rs"]
mod wifi_ip;
#[path = "../wifi/wifi_sta.rs"]
mod wifi_sta;
#[allow(dead_code)]
#[path = "../wifi/wifilist.rs"]
mod wifilist;
use core::mem::MaybeUninit;
use json::Result;
use kit::{
    Global, app,
    board::{board_init, board_restore},
    card, display,
    hw::{Reg, bit, sync_cpu},
    keys, platform,
};
use model::{Entry, text};
use netstack::{Link, Net};
use storage::Store;
static STORE: Global<Store> = Global::new(Store::new());
static CATALOG: Global<catalog::Catalog> = Global::new(catalog::Catalog::new());
// This permitted low RAM is not cleared by app entry. Initialize before borrowing.
#[cfg_attr(target_arch = "pi32v2", unsafe(link_section = ".dma"))]
static FAVS: Global<MaybeUninit<library::Favourites>> = Global::new(MaybeUninit::zeroed());
static LIBRARY: Global<library::Library> = Global::new(library::Library::new());
static NET: Global<MaybeUninit<netstack::Storage<'static>>> = Global::new(MaybeUninit::zeroed());
static SCROLL: Global<i16> = Global::new(0);
static LOAD_REQUESTED: Global<bool> = Global::new(false);
static LSB: Global<u32> = Global::new(0);
const KNOB_BACK: u32 = 1 << 31;
const WHITE: u16 = ui::TEXT;
const GREEN: u16 = ui::MINT;
const BLUE: u16 = ui::CYAN;
kit::app!(main);
fn card_on() {
    let l = LSB.read();
    card::open(l);
    card::fast(l);
}
static SCREEN: Global<ui::Screen> = Global::new(ui::Screen::new());
fn line(row: u32, color: u16, b: &[u8]) {
    unsafe { SCREEN.get() }.set(row as usize, color, b);
}
fn clear(title: &[u8]) {
    unsafe { SCREEN.get() }.clear(title);
}
fn paint() {
    // Single polled owner; rendering does not re-enter the screen.
    card::close();
    unsafe { SCREEN.get() }.draw(|y, bytes| {
        display::pixels(0, y, 240, 1, bytes);
        app::feed();
        sample_knobs();
    });
    card_on();
}
fn progress(done: u32, total: u32) {
    paint();
    card::close();
    let percent = if total == 0 {
        0
    } else {
        done.saturating_mul(100) / total
    };
    display::rect(12, 211, 216, 10, ui::BORDER);
    display::rect(14, 213, 212, 6, ui::PANEL);
    display::rect(14, 213, 212 * percent.min(100) / 100, 6, ui::CYAN);
    unsafe { SCREEN.get() }.invalidate_progress();
    card_on();
}
fn sample_knobs() {
    keys::poll_knobs(bsp::fm1_time::ticks() / bsp::fm1_time::TICKS_PER_US / 1000);
}
fn pressed(k: &mut keys::Keys) -> u32 {
    paint();
    loop {
        app::feed();
        platform::hal_delay_us(700);
        sample_knobs();
        let old_buttons = k.buttons;
        let old_piano = k.piano;
        keys::scan(k);
        if unsafe { SCREEN.get() }.searching()
            && ((old_buttons ^ k.buttons) & (keys::OCT_UP | keys::OCT_DOWN) != 0
                || old_piano != k.piano)
            && k.piano_pressed == 0
        {
            return 0;
        }
        let [turn, navigate] = keys::take_knobs();
        SCROLL.set(SCROLL.read().saturating_add(turn));
        let scroll = SCROLL.read();
        if navigate > 0 {
            return keys::PLAY;
        }
        if navigate < 0 {
            return keys::REC | KNOB_BACK;
        }
        if scroll > 0 {
            SCROLL.set(scroll - 1);
            return keys::NEXT;
        }
        if scroll < 0 {
            SCROLL.set(scroll + 1);
            return keys::PREV;
        }
        if k.buttons_pressed != 0 || k.piano_pressed != 0 {
            return k.buttons_pressed;
        }
    }
}
fn release(k: &mut keys::Keys) {
    while {
        sample_knobs();
        keys::scan(k);
        k.buttons != 0
    } {
        app::feed();
        platform::hal_delay_us(10000);
    }
}
fn message(k: &mut keys::Keys, title: &[u8], msg: &[u8]) {
    clear(title);
    for (i, b) in msg.chunks(20).take(10).enumerate() {
        line(i as u32 + 2, WHITE, b);
    }
    line(14, BLUE, b"PLAY OR REC: BACK");
    release(k);
    loop {
        if pressed(k) & (keys::PLAY | keys::REC) != 0 {
            break;
        }
    }
}
fn menu(k: &mut keys::Keys, title: &[u8], items: &[&[u8]], root: bool) -> Option<usize> {
    let mut at = 0;
    release(k);
    loop {
        clear(title);
        unsafe { SCREEN.get() }.menu();
        let first = at / 6 * 6;
        for (i, item) in items.iter().enumerate().skip(first).take(6) {
            line(
                (i - first) as u32 * 2 + 2,
                if i == at { GREEN } else { WHITE },
                item,
            );
        }
        line(
            14,
            BLUE,
            if root {
                b"REC BUTTON: EXIT"
            } else {
                b"ALGO SCROLL / PRESET GO-BACK"
            },
        );
        let p = pressed(k);
        if p & keys::REC != 0 && (!root || p & KNOB_BACK == 0) {
            return None;
        }
        if p & keys::PREV != 0 {
            at = at.saturating_sub(1);
        }
        if p & keys::NEXT != 0 {
            at = (at + 1).min(items.len() - 1);
        }
        if p & keys::PLAY != 0 {
            return Some(at);
        }
    }
}
fn error(k: &mut keys::Keys, e: &str) {
    kit::log!(e.as_bytes());
    message(k, b"COULD NOT FINISH", e.as_bytes());
}
fn query(k: &mut keys::Keys, out: &mut [u8; 41]) -> bool {
    release(k);
    loop {
        clear(b"SEARCH FIRMWARE");
        unsafe { SCREEN.get() }.paragraph(2, WHITE, text(out), 36, 2, false);
        line(5, ui::DIM, b"PLAY THE KEY UNDER EACH LETTER");
        line(6, ui::DIM, b"OCT- CAPITALS / OCT+ NUMBERS");
        let layer = kit::textentry::layer(k.buttons);
        line(
            7,
            BLUE,
            match layer {
                kit::textentry::UPPER => b"CAPITAL LETTERS",
                kit::textentry::SYMBOLS => b"NUMBERS / SYMBOLS / _ SPACE",
                _ => b"LOWERCASE LETTERS",
            },
        );
        let mut labels = [0u8; 27];
        for (key, label) in labels.iter_mut().enumerate() {
            *label = match kit::textentry::char_for(key as u32, layer) {
                0 => b'<',
                1 => b' ',
                b' ' => b'_',
                c => c,
            };
        }
        unsafe { SCREEN.get() }.keyboard(&labels, k.piano);
        line(13, ui::DIM, b"F3 FIRST KEY / G5 < DELETE");
        line(14, BLUE, b"PLAY: SEARCH / REC: CANCEL");
        let p = pressed(k);
        if p & keys::REC != 0 {
            return false;
        }
        if p & keys::PLAY != 0 {
            return true;
        }
        kit::textentry::type_keys(out, 40, k.piano_pressed, kit::textentry::layer(k.buttons));
    }
}
struct RadioLink {
    radio: net::Radio,
    station: seam::Station,
    cancel: bool,
}
impl Link for RadioLink {
    fn recv(&mut self, b: &mut [u8]) -> usize {
        for _ in 0..8 {
            let mut n = 0;
            let st = &self.station;
            if !self
                .radio
                .next_frame(&mut |f| n = seam::to_ethernet(st, f, b).unwrap_or(0))
            {
                return 0;
            }
            if n != 0 {
                return n;
            }
        }
        0
    }
    fn send(&mut self, f: &[u8]) {
        let st = &mut self.station;
        self.radio.send_frame(|b| st.to_dot11(f, b) as u32);
    }
    fn now_us(&mut self) -> i64 {
        self.radio.now_us()
    }
    fn idle(&mut self) {
        app::feed();
        platform::hal_delay_us(500);
    }
    fn cancelled(&mut self) -> bool {
        self.cancel |= kit::board::board_keys() & kit::board::KEY_RECOVERY != 0;
        self.cancel
    }
}
#[inline(never)]
fn online<T>(
    s: &mut Store,
    task: impl FnOnce(&mut Store, &mut Net<'_>, &mut RadioLink, u32, &[u8; 32]) -> Result<T>,
) -> Result<T> {
    if !s.clock_ok {
        return Err("CLOCK STATE DAMAGED. CHECK SD");
    }
    let mut list = wifilist::List::new();
    let mut wifi = [0; 4096];
    let f = s
        .volume
        .find(s.volume.root(), b"WIFI    TXT")?
        .ok_or("SET UP WIFI APP FIRST")?;
    if f.size > 4096 || !s.volume.read(&f, 0, &mut wifi[..f.size as usize]) {
        return Err("WIFI.TXT READ ERROR");
    }
    list.read(&wifi[..f.size as usize]);
    if list.count == 0 {
        return Err("SET UP WIFI APP FIRST");
    }
    clear(b"JOINING WIFI");
    line(14, BLUE, b"REC: CANCEL");
    let network = &list.net[list.in_use.min(list.count - 1)];
    // Safety: every operation drops its RadioLink and Net before another operation claims them.
    let mut radio = unsafe { net::Radio::claim() };
    let mut joined = network::Joined::default();
    if let Some(why) = radio.join_cancellable(
        network.ssid(),
        network.pass(),
        |step| progress(step as u32, network::STEPS as u32),
        &mut joined,
        &mut || kit::board::board_keys() & kit::board::KEY_RECOVERY != 0,
    ) {
        radio.off();
        return Err(why);
    }
    let (mac, bssid, protect, [ip, netmask, gateway, dns]) = radio.lease();
    let mut link = RadioLink {
        radio,
        station: seam::Station {
            mac,
            bssid,
            protect,
            seq: 0,
        },
        cancel: false,
    };
    let result = (|| {
        let mut entropy = [0u8; 32];
        let mut prev = 0;
        for i in 0..8 {
            let v = bsp::fm1_ble::rng32();
            if v == 0 || v == u32::MAX || (i != 0 && v == prev) {
                return Err("HARDWARE RNG FAILED");
            }
            entropy[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            prev = v;
        }
        let seed = u64::from_le_bytes(entropy[..8].try_into().map_err(|_| "RANDOM SEED")?);
        let st = unsafe {
            let p = NET.get();
            core::ptr::write_bytes(p.as_mut_ptr(), 0, 1);
            netstack::Storage::init(p)
        };
        let mut net = Net::new(
            st,
            &mut link,
            &netstack::Lease {
                mac,
                ip,
                netmask,
                gateway,
                dns,
            },
            seed,
        );
        clear(b"SETTING CLOCK");
        line(2, WHITE, b"VALIDATING HTTPS TIME");
        let mut nonce = [0; 8];
        nonce.copy_from_slice(&entropy[8..16]);
        let now = net
            .sntp(&mut link, nonce, s.clock)
            .map_err(|_| "CLOCK UNAVAILABLE. RETRY WIFI")?;
        s.save_clock(now, s.checked)?;
        task(s, &mut net, &mut link, now, &entropy)
    })();
    link.radio.off();
    result
}
#[inline(never)]
fn fetch(
    s: &mut Store,
    n: &mut Net<'_>,
    l: &mut RadioLink,
    now: u32,
    entropy: &[u8; 32],
    url: &[u8],
    name: &[u8; 11],
    limit: u32,
) -> Result<storage::Stage> {
    let mut stage = s.stage(name, limit)?;
    let mut why = None;
    let mut last = 0;
    let r = tls::get(n, l, url, now, entropy, &mut |b| {
        if let Err(e) = stage.push(&mut s.volume, b) {
            why = Some(e);
            return false;
        }
        if stage.size - last >= 16384 {
            last = stage.size;
            progress(stage.size, limit);
        }
        true
    });
    if let Some(e) = why {
        return Err(e);
    }
    r?;
    s.finish(&mut stage)?;
    Ok(stage)
}
#[inline(never)]
fn refresh(s: &mut Store) -> Result<()> {
    online(s, |s, n, l, now, entropy| {
        if s.checked != 0 && now.saturating_sub(s.checked) < 86400 {
            return Err("CATALOG CHECKED TODAY. USE CACHE");
        }
        s.save_clock(now, now)?;
        clear(b"GETTING CATALOGUE");
        let stage = fetch(
            s,
            n,
            l,
            now,
            entropy,
            b"https://thefirmwarehub.com/catalog.json",
            storage::RAW_NAME,
            storage::RAW_LIMIT,
        )?;
        s.verify(&stage, None)?;
        let f = s
            .volume
            .find(s.folder, storage::RAW_NAME)?
            .ok_or("NO CATALOG FILE")?;
        clear(b"READING CATALOGUE");
        catalog::normalize(s, f)?;
        s.remove_if(storage::RAW_NAME)?;
        s.volume.commit()
    })
}
#[inline(never)]
fn download(s: &mut Store, e: &Entry, jedec: u32) -> Result<()> {
    if !e.compatible(jedec) {
        return Err("INCOMPATIBLE FLASH CHIP");
    }
    if !e.downloadable() {
        return Err("MAKER INSTALLER REQUIRED");
    }
    // Existing Slots keeps 40 packages + snapshots. Reserve space for this file, the current save and the new slot.
    if s.slots_used()? > 37 {
        return Err("SLOTS FULL. REMOVE OLD PACKAGES IN SLOTS");
    }
    online(s, |s, n, l, now, entropy| {
        let mut lookup = [0; 512];
        let len = catalog::lookup_url(e, &mut lookup)?;
        clear(b"FINDING MAKER FILE");
        let lookup_stage = fetch(
            s,
            n,
            l,
            now,
            entropy,
            &lookup[..len],
            storage::RAW_NAME,
            1024 * 1024,
        )?;
        s.verify(&lookup_stage, None)?;
        let raw = s
            .volume
            .find(s.folder, storage::RAW_NAME)?
            .ok_or("MISSING RELEASE")?;
        let mut url = [0; 1024];
        let mut j = json::Json::new(storage::Reader::new(&mut s.volume, raw));
        catalog::resolve(&mut j, e, &mut url)?;
        clear(b"DOWNLOADING FIRMWARE");
        line(2, WHITE, text(&e.name));
        line(14, BLUE, b"REC: CANCEL");
        let stage = fetch(s, n, l, now, entropy, text(&url), storage::GET_NAME, e.size)?;
        if stage.size != e.size {
            return Err("PACKAGE SIZE MISMATCH");
        }
        clear(b"CHECKING SD FILE");
        s.verify(&stage, Some(&e.sha))?;
        let alias = s.available_alias()?;
        s.publish_package(&stage, e, &alias)?;
        s.remove_if(storage::RAW_NAME)?;
        s.volume.commit()
    })
}
fn pages(k: &mut keys::Keys, title: &[u8], body: &[u8]) {
    let mut page = 0;
    release(k);
    loop {
        clear(title);
        let start = page * 220;
        for (i, b) in body
            .get(start..)
            .unwrap_or(b"")
            .chunks(20)
            .take(11)
            .enumerate()
        {
            line(i as u32 + 2, WHITE, b);
        }
        line(14, BLUE, b"PLAY:NEXT REC:BACK");
        let p = pressed(k);
        if p & keys::REC != 0 {
            return;
        }
        if p & keys::PLAY != 0 {
            page = if (page + 1) * 220 < body.len() {
                page + 1
            } else {
                0
            };
        }
    }
}
fn info(k: &mut keys::Keys, e: &Entry) {
    loop {
        match menu(
            k,
            b"FIRMWARE INFO",
            &[
                b"DESCRIPTION",
                b"VERSION AND SIZE",
                b"MAKER SOURCE",
                b"BACK",
            ],
            false,
        ) {
            Some(0) => pages(k, b"DESCRIPTION", text(&e.description)),
            Some(1) => {
                clear(b"VERSION AND SIZE");
                for (i, b) in text(&e.version).chunks(20).take(2).enumerate() {
                    line(i as u32 + 2, WHITE, b);
                }
                let mut digits = [b' '; 20];
                let mut n = e.size;
                for d in digits[..10].iter_mut().rev() {
                    *d = b'0' + (n % 10) as u8;
                    n /= 10;
                }
                digits[11..16].copy_from_slice(b"BYTES");
                line(5, WHITE, &digits);
                line(
                    7,
                    WHITE,
                    if e.beta {
                        b"BETA RELEASE"
                    } else {
                        b"NOT MARKED BETA"
                    },
                );
                line(
                    9,
                    WHITE,
                    if e.chip == 1 {
                        b"OLDER FLASH ONLY"
                    } else if e.chip == 2 {
                        b"NEW FLASH SUPPORTED"
                    } else {
                        b"CHIP SUPPORT UNKNOWN"
                    },
                );
                line(14, BLUE, b"PLAY OR REC: BACK");
                release(k);
                pressed(k);
            }
            Some(2) => {
                if e.repo[0] == 0 {
                    message(
                        k,
                        b"CUSTOM FIRMWARE",
                        b"Custom file supplied by its owner. No Firmware Hub source record.",
                    );
                    continue;
                }
                let mut url = [0; 160];
                let prefix = b"https://github.com/";
                url[..prefix.len()].copy_from_slice(prefix);
                url[prefix.len()..prefix.len() + text(&e.repo).len()]
                    .copy_from_slice(text(&e.repo));
                pages(k, b"MAKER SOURCE", text(&url));
            }
            _ => return,
        }
    }
}
/// Downloads new packages without changing or deleting saved versions or flash.
#[inline(never)]
fn update_all(
    k: &mut keys::Keys,
    s: &mut Store,
    c: &catalog::Catalog,
    lib: &mut library::Library,
    jedec: u32,
) {
    let mut pending = 0usize;
    let mut unsupported = 0usize;
    for i in 0..c.count {
        match c.entry(s, i) {
            Ok(e) if lib.update(&e) => {
                if e.downloadable() && e.compatible(jedec) {
                    pending += 1;
                } else {
                    unsupported += 1;
                }
            }
            Ok(_) => {}
            Err(why) => {
                error(k, why);
                return;
            }
        }
        app::feed();
    }
    if pending == 0 {
        message(
            k,
            b"UPDATES",
            if unsupported > 0 {
                b"Updates exist but have no compatible downloadable package. Existing versions are kept."
            } else {
                b"Saved firmware is current with the cached catalogue. Refresh catalogue to check online."
            },
        );
        return;
    }
    if menu(
        k,
        b"DOWNLOAD ALL UPDATES",
        &[b"DOWNLOAD AVAILABLE UPDATES", b"CANCEL"],
        false,
    ) != Some(0)
    {
        return;
    }
    for i in 0..c.count {
        let result = (|| -> Result<()> {
            let e = c.entry(s, i)?;
            if lib.update(&e) && e.downloadable() && e.compatible(jedec) {
                download(s, &e, jedec)?;
                lib.load(s)?;
            }
            Ok(())
        })();
        if let Err(why) = result {
            error(k, why);
            message(k,b"UPDATE ALL STOPPED",b"Completed downloads were kept. Older versions are safe. Retry to download remaining updates.");
            return;
        }
        app::feed();
    }
    message(
        k,
        b"UPDATES SAVED",
        if unsupported > 0 {
            b"Compatible updates saved alongside old versions. Some unavailable or incompatible packages were skipped. Nothing was installed."
        } else {
            b"Available updates saved alongside old versions. Choose a firmware to install separately."
        },
    );
}
#[inline(never)]
fn confirm_delete(k: &mut keys::Keys, e: &Entry) -> bool {
    clear(b"DELETE SAVED VERSION");
    unsafe { SCREEN.get() }.paragraph(2, WHITE, text(&e.name), 36, 3, false);
    unsafe { SCREEN.get() }.paragraph(5, BLUE, text(&e.version), 36, 2, false);
    line(7, WHITE, b"HOLD PHYSICAL PLAY FOR 2 SECONDS");
    line(9, ui::DIM, b"REMOVES THIS SD FILE ONLY");
    line(10, ui::DIM, b"INSTALLED FIRMWARE IS UNCHANGED");
    line(11, ui::DIM, b"OTHER VERSIONS AND BACKUPS KEPT");
    line(14, BLUE, b"REC OR PRESET BACK: CANCEL");
    release(k);
    paint();
    let mut hold = confirm::Hold::new(2_000_000 * bsp::fm1_time::TICKS_PER_US);
    loop {
        app::feed();
        sample_knobs();
        keys::scan(k);
        let [_, back] = keys::take_knobs();
        match hold.poll(
            bsp::fm1_time::ticks(),
            k.buttons & keys::PLAY != 0,
            k.buttons & keys::REC != 0 || back < 0,
        ) {
            confirm::Decision::Confirmed => return true,
            confirm::Decision::Cancelled => return false,
            _ => {}
        }
        platform::hal_delay_us(700);
    }
}
#[inline(never)]
fn detail(
    k: &mut keys::Keys,
    s: &mut Store,
    e: &Entry,
    available: bool,
    local_alias: Option<[u8; 8]>,
    c: &catalog::Catalog,
    favs: &mut library::Favourites,
    lib: &mut library::Library,
    jedec: u32,
) {
    let custom = text(&e.kind) == b"custom" || e.id[0] == 0;
    let latest = if custom {
        None
    } else {
        match c.latest(s, &e.id) {
            Ok(e) => e,
            Err(why) => {
                error(k, why);
                None
            }
        }
    };
    let mut action = 3;
    release(k);
    loop {
        clear(b"");
        unsafe { SCREEN.get() }.paragraph(0, WHITE, text(&e.name), 18, 2, true);
        line(2, ui::DIM, text(&e.author));
        line(3, BLUE, text(&e.version));
        unsafe { SCREEN.get() }.paragraph(4, ui::DIM, text(&e.description), 36, 4, false);
        line(
            8,
            BLUE,
            if custom {
                b"ON SD - CUSTOM / SOURCE UNVERIFIED"
            } else if latest.as_ref().is_some_and(|entry| lib.update(entry)) {
                b"ON SD / UPDATE AVAILABLE"
            } else if lib.saved(e) {
                if latest.as_ref().is_some_and(|latest| latest.sha == e.sha) {
                    b"ON SD - CURRENT IN CATALOGUE"
                } else if latest.is_some() {
                    b"ON SD - OLDER SAVED VERSION"
                } else {
                    b"ON SD - SAVED VERSION"
                }
            } else if !available {
                b"LOCAL OR UNAVAILABLE"
            } else if !e.compatible(jedec) {
                b"INCOMPATIBLE CHIP"
            } else if lib.update(e) {
                b"ON SD / UPDATE AVAILABLE"
            } else if e.chip == 0 {
                b"CHIP SUPPORT UNKNOWN"
            } else if e.beta {
                b"BETA"
            } else {
                b"FM-1 FIRMWARE"
            },
        );
        unsafe { SCREEN.get() }.button(
            9,
            if action == 3 { GREEN } else { WHITE },
            if lib.saved(e) || !available {
                b"INSTALL FIRMWARE"
            } else {
                b"DOWNLOAD AND INSTALL"
            },
        );
        if !custom {
            unsafe { SCREEN.get() }.button(
                10,
                if action == 0 { GREEN } else { WHITE },
                if latest.as_ref().is_some_and(|entry| lib.update(entry)) {
                    b"DOWNLOAD AVAILABLE UPDATE"
                } else if lib.saved(e) {
                    b"CHECK / DOWNLOAD UPDATE"
                } else if lib.update(e) {
                    b"DOWNLOAD UPDATE TO SD"
                } else {
                    b"DOWNLOAD TO SD"
                },
            );
            unsafe { SCREEN.get() }.button(
                11,
                if action == 1 { GREEN } else { WHITE },
                if favs.has(&e.id) {
                    b"REMOVE FAVOURITE"
                } else {
                    b"ADD FAVOURITE"
                },
            );
        }
        unsafe { SCREEN.get() }.button(
            12,
            if action == 2 { GREEN } else { WHITE },
            b"SOURCE / INFO",
        );
        let saved_alias = local_alias.or_else(|| {
            lib.versions[..lib.count]
                .iter()
                .position(|v| e.id[0] != 0 && v.id == e.id && v.sha == e.sha)
                .map(|i| lib.files[i].file.name)
        });
        if saved_alias.is_some() {
            unsafe { SCREEN.get() }.button(
                13,
                if action == 4 { GREEN } else { WHITE },
                b"DELETE FROM SD",
            );
        }
        line(14, BLUE, b"REC: BACK");
        let p = pressed(k);
        if p & keys::REC != 0 {
            return;
        }
        let normal = [3usize, 0, 1, 2, 4];
        let custom_actions = [3usize, 2, 4];
        let actions = if custom {
            &custom_actions[..]
        } else {
            &normal[..]
        };
        let actions = if saved_alias.is_some() {
            actions
        } else {
            &actions[..actions.len() - 1]
        };
        let mut position = actions.iter().position(|v| *v == action).unwrap_or(0);
        if p & keys::PREV != 0 {
            position = position.saturating_sub(1);
        }
        if p & keys::NEXT != 0 {
            position = (position + 1).min(actions.len() - 1);
        }
        action = actions[position];
        if p & keys::PLAY == 0 {
            continue;
        }
        match action {
            0 => {
                if lib.saved(e) || !available {
                    match latest.as_ref() {
                        Some(latest) if !lib.saved(latest) => {
                            match download(s, latest, jedec) {
                                Ok(()) => { if let Err(why)=lib.load(s) { error(k,why); } else { message(k,b"UPDATE SAVED",b"New version saved alongside older versions. Choose it in Browse to install."); } },
                                Err(why)=>error(k,why),
                            }
                        },
                        Some(_) => message(k,b"CURRENT ON SD",b"Latest cached catalogue version is already saved. Refresh catalogue to check online."),
                        None => message(k,b"NO CATALOGUE ENTRY",b"This saved firmware is no longer listed. Existing files are kept."),
                    }
                    continue;
                }
                match download(s, e, jedec) {
                    Ok(()) => {
                        if let Err(why) = lib.load(s) {
                            error(k, why);
                            continue;
                        }
                        message(
                            k,
                            b"SAVED TO SD",
                            b"Choose INSTALL FIRMWARE. Hold PLAY on the confirmation screen.",
                        );
                    }
                    Err(e) => error(k, e),
                }
            }
            1 => {
                if e.id[0] == 0 {
                    error(k, "LOCAL PACKAGE HAS NO HUB ID")
                } else if let Err(e) = favs.toggle(s, e) {
                    error(k, e)
                }
            }
            3 => {
                if app::folder() == 0 {
                    error(k, "LOAD FROM SD LAUNCHER TO INSTALL");
                    continue;
                }
                if !lib.saved(e) && available {
                    if let Err(why) = download(s, e, jedec) {
                        error(k, why);
                        continue;
                    }
                    if let Err(why) = lib.load(s) {
                        error(k, why);
                        continue;
                    }
                }
                let found = local_alias.or_else(|| {
                    lib.versions[..lib.count]
                        .iter()
                        .position(|v| v.id == e.id && v.sha == e.sha)
                        .map(|i| lib.files[i].file.name)
                });
                if let Some(alias) = found {
                    let bytes = kit::fwrequest::encode(alias);
                    let result = (|| -> Result<()> {
                        let mut stage = s.stage(b"REQUEST TMP", 512)?;
                        stage.push(&mut s.volume, &bytes)?;
                        s.finish(&mut stage)?;
                        s.verify(&stage, None)?;
                        s.publish(&stage, kit::fwrequest::NAME)
                    })();
                    match result {
                        Ok(()) => {
                            LOAD_REQUESTED.set(true);
                            return;
                        }
                        Err(why) => error(k, why),
                    }
                } else {
                    error(k, "SELECT A VERIFIED DOWNLOADED FILE")
                }
            }
            4 => {
                if let Some(alias) = saved_alias {
                    let index = lib.files[..lib.count]
                        .iter()
                        .position(|f| f.file.name == alias);
                    let selected = match index.map(|i| lib.entry(s, i)) {
                        Some(Ok(selected)) => selected,
                        Some(Err(why)) => {
                            error(k, why);
                            return;
                        }
                        None => {
                            error(k, "SAVED FILE NOT FOUND");
                            return;
                        }
                    };
                    if confirm_delete(k, &selected) {
                        match lib.delete(s,alias) {
                            Ok(())=>message(k,b"REMOVED FROM SD",b"This saved version was deleted. Other versions, favourites and firmware backups are kept."),
                            Err(why)=>error(k,why),
                        }
                        return;
                    }
                }
            }
            _ => info(k, e),
        }
    }
}
#[inline(never)]
fn browse(
    k: &mut keys::Keys,
    s: &mut Store,
    c: &catalog::Catalog,
    f: &mut library::Favourites,
    l: &mut library::Library,
    mode: usize,
    jedec: u32,
) {
    let mut q = [0; 41];
    let mut category = 0;
    let mut sort = 0usize;
    let kinds: [&[u8]; 7] = [
        b"", b"synth", b"groove", b"drums", b"chords", b"tracker", b"other",
    ];
    let mut at = 0;
    let mut list = [0u16; model::MAX_ENTRIES];
    let mut count = 0;
    let mut dirty = true;
    loop {
        if dirty {
            count = 0;
            let result = (|| -> Result<()> {
                if mode == 2 {
                    for i in 0..l.count {
                        let e = l.entry(s, i)?;
                        if e.matches(text(&q)) {
                            list[count] = i as u16;
                            count += 1;
                        }
                    }
                } else if mode == 1 {
                    for i in 0..f.count {
                        if model::contains(&f.items[i].name, text(&q)) {
                            list[count] = i as u16;
                            count += 1;
                        }
                    }
                } else {
                    for i in 0..c.count {
                        let e = c.entry(s, i)?;
                        if e.matches(text(&q))
                            && (category == 0 || text(&e.kind) == kinds[category])
                            && (mode != 3 || l.update(&e))
                        {
                            list[count] = i as u16;
                            count += 1;
                        }
                    }
                }
                if mode == 0 || mode == 3 {
                    c.sort_indices(&mut list[..count], sort == 0);
                }
                Ok(())
            })();
            if let Err(e) = result {
                error(k, e);
                return;
            }
            dirty = false;
        }
        if at >= count {
            at = count.saturating_sub(1);
        }
        clear(match mode {
            1 => b"FAVOURITES",
            2 => b"DOWNLOADED",
            3 => b"UPDATES",
            _ => b"BROWSE FIRMWARE",
        });
        line(
            1,
            BLUE,
            if category == 0 {
                b"ALL CATEGORIES"
            } else {
                kinds[category]
            },
        );
        if count == 0 {
            line(3, WHITE, b"NO MATCHES");
        }
        unsafe { SCREEN.get() }.cards();
        let page = at / 3 * 3;
        for row in 0..3 {
            let pos = page + row;
            if pos >= count {
                break;
            }
            let index = (list[pos] & 0x7fff) as usize;
            let result = if mode == 2 {
                l.entry(s, index)
            } else if mode == 1 {
                let mut e = Entry::new();
                e.id = f.items[index].id;
                e.name = f.items[index].name;
                Ok(e)
            } else {
                c.entry(s, index)
            };
            if let Ok(e) = result {
                line(
                    row as u32 * 3 + 3,
                    if pos == at { GREEN } else { WHITE },
                    text(&e.name),
                );
                line(row as u32 * 3 + 4, ui::DIM, text(&e.author));
                line(
                    row as u32 * 3 + 5,
                    ui::MINT,
                    if l.saved(&e) {
                        b"SAVED TO SD"
                    } else if l.update(&e) {
                        b"ON SD / UPDATE AVAILABLE"
                    } else if e.beta {
                        b"BETA RELEASE"
                    } else {
                        text(&e.kind)
                    },
                );
            }
        }
        if (mode == 0 || mode == 3) && !c.has_popularity() {
            line(2, ui::DIM, b"NO COUNTS - REFRESH CATALOGUE");
        } else if count > 0 && (mode == 0 || mode == 3) {
            if let Ok(e) = c.entry(s, (list[at] & 0x7fff) as usize) {
                let mut label = [b' '; 20];
                let mut value = e.installs;
                for b in label[..7].iter_mut().rev() {
                    *b = b'0' + (value % 10) as u8;
                    value /= 10;
                }
                label[8..20].copy_from_slice(b"HUB INSTALLS");
                line(2, ui::DIM, &label);
            }
        }
        line(12, BLUE, b"F3 FIND G3 TYPE A3 SORT");
        line(
            14,
            BLUE,
            if sort == 0 && !c.has_popularity() {
                b"A-Z UNTIL CATALOGUE REFRESH"
            } else if sort == 0 {
                b"MOST DOWNLOADED"
            } else {
                b"A-Z / PLAY: OPEN"
            },
        );
        let p = pressed(k);
        if p & keys::REC != 0 {
            return;
        }
        if p & keys::PREV != 0 && count > 0 {
            at = at.saturating_sub(1);
        }
        if p & keys::NEXT != 0 && count > 0 {
            at = (at + 1).min(count - 1);
        }
        if k.piano_pressed & (1 << 4) != 0 {
            dirty = true;
            sort = (sort + 1) % 2;
            at = 0;
        }
        if k.piano_pressed & 1 != 0 {
            dirty = true;
            query(k, &mut q);
            at = 0;
        }
        if k.piano_pressed & (1 << 2) != 0 && mode != 1 && mode != 2 {
            dirty = true;
            category = (category + 1) % kinds.len();
            at = 0;
        }
        if p & keys::PLAY != 0 && count > 0 {
            let i = (list[at] & 0x7fff) as usize;
            let result = if mode == 2 {
                l.entry(s, i).map(|e| (e, false))
            } else if mode == 1 {
                let fav = f.items[i];
                let mut found = None;
                for n in 0..c.count {
                    if let Ok(e) = c.entry(s, n) {
                        if e.id == fav.id {
                            found = Some(e);
                            break;
                        }
                    }
                }
                Ok(if let Some(e) = found {
                    (e, true)
                } else {
                    let mut e = Entry::new();
                    e.id = fav.id;
                    e.name = fav.name;
                    model::set(&mut e.description,b"This entry is no longer in the catalogue. Saved packages remain in Slots.");
                    (e, false)
                })
            } else {
                c.entry(s, i).map(|e| (e, true))
            };
            match result {
                Ok((e, available)) => {
                    detail(
                        k,
                        s,
                        &e,
                        available,
                        if mode == 2 {
                            Some(l.files[i].file.name)
                        } else {
                            None
                        },
                        c,
                        f,
                        l,
                        jedec,
                    );
                    dirty = true;
                }
                Err(e) => error(k, e),
            }
            if LOAD_REQUESTED.read() {
                return;
            }
        }
    }
}
const CLK_CON: Reg = Reg::at::<0x1000c>();
const CLK_SEL: Reg = Reg::at::<0x10014>();
fn clock(byte: u32) {
    CLK_CON.clear(bit(8));
    sync_cpu();
    CLK_SEL.write((CLK_SEL.read() & !255) | byte);
    sync_cpu();
    CLK_CON.set(bit(8));
    sync_cpu();
}
fn main(lsb: u32) -> i32 {
    if app::board() != 1 {
        return 1;
    }
    let old = CLK_SEL.read() & 255;
    let actual = if old == 6 {
        clock(2);
        platform::hal_timer_clock(53);
        53
    } else {
        lsb
    };
    LSB.set(actual);
    bsp::fm1_time::init();
    board_init(false);
    keys::init(false);
    keys::enable_knobs();
    display::init(1);
    let result = run();
    card_on();
    card::finish();
    card::close();
    board_restore();
    if old == 6 {
        clock(6);
        platform::hal_timer_clock(lsb);
    }
    if LOAD_REQUESTED.read() {
        kit::fwrequest::RETURN_TO_SLOTS
    } else if result.is_ok() {
        0
    } else {
        1
    }
}
#[inline(never)]
fn run() -> Result<()> {
    let mut k = keys::Keys::default();
    let (s, c, f, l) = unsafe {
        (
            STORE.get(),
            CATALOG.get(),
            library::Favourites::init(FAVS.get()),
            LIBRARY.get(),
        )
    };
    card::open(LSB.read());
    let sectors = card::start_card(LSB.read());
    if sectors == 0 {
        message(&mut k, b"NO SD CARD", b"Insert a FAT32 card.");
        return Err("NO CARD");
    }
    card::fast(LSB.read());
    if let Err(e) = s.open(sectors) {
        error(&mut k, e);
        return Err(e);
    }
    for r in [c.load(s), f.load(s), l.load(s)] {
        if let Err(e) = r {
            error(&mut k, e);
        }
    }
    if !platform::flash_init(1, 1) {
        return Err("FLASH CHIP UNAVAILABLE");
    }
    let jedec = platform::flash_jedec();
    loop {
        if LOAD_REQUESTED.read() {
            return Ok(());
        }
        match menu(
            &mut k,
            b"M-DECK",
            &[
                b"BROWSE",
                b"FAVOURITES",
                b"DOWNLOADED",
                b"UPDATES",
                b"REFRESH CATALOGUE",
                b"UPLOAD FIRMWARE",
                b"ABOUT",
            ],
            true,
        ) {
            Some(mode @ 0..=2) => browse(&mut k, s, c, f, l, mode, jedec),
            Some(3) => {
                match menu(
                    &mut k,
                    b"FIRMWARE UPDATES",
                    &[
                        b"VIEW AVAILABLE UPDATES",
                        b"REFRESH CATALOGUE ONLINE",
                        b"DOWNLOAD ALL UPDATES",
                        b"BACK",
                    ],
                    false,
                ) {
                    Some(0) => browse(&mut k, s, c, f, l, 3, jedec),
                    Some(1) => match refresh(s) {
                        Ok(()) => {
                            c.load(s)?;
                            message(&mut k,b"CATALOGUE UPDATED",b"Open Updates to download individual updates or all updates to SD.");
                        }
                        Err(why) => error(&mut k, why),
                    },
                    Some(2) => update_all(&mut k, s, c, l, jedec),
                    _ => {}
                }
            }
            Some(4) => match refresh(s) {
                Ok(()) => {
                    c.load(s)?;
                    message(
                        &mut k,
                        b"CATALOGUE UPDATED",
                        b"Browse firmware or check Updates. Refresh available once a day.",
                    );
                }
                Err(e) => error(&mut k, e),
            },
            Some(5) => {
                custom::run(s, &mut k, &mut l.files);
                l.load(s)?;
            }
            Some(6) => {
                message(&mut k,b"FIRMWARE LIST",b"The Firmware Hub https://thefirmwarehub.com CC BY 4.0. Normalized FM-1 catalogue. Maker texts belong to makers. Source links in Info. M-Deck 0.7-dev");
            }
            _ => return Ok(()),
        }
    }
}
