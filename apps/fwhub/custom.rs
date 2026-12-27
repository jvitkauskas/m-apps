// SPDX-License-Identifier: MIT
//! Unified custom-file mode. Borrows M-Deck's UI, card and networking resources.
use crate::json::Result;
use crate::netstack::{Link, Net};
use crate::{
    NET, RadioLink, SCREEN, app, bsp, import, keys, net, netstack, network, receiver, request,
    seam, storage, wifilist,
};
use crate::{clear, message, paint, pressed as press};
fn line(row: usize, color: u16, text: &[u8]) {
    crate::line(row as u32, color, text);
}
use crate::ui;
#[inline(never)]
fn sd_import(
    s: &mut storage::Store,
    k: &mut keys::Keys,
    files: &mut [kit::fat::Named; 40],
) -> Result<()> {
    let mut folder = s.volume.root();
    s.volume.make_folder(&mut folder, b"IMPORT     ")?;
    s.volume.commit()?;
    let (count, more) = s.volume.list_named(folder, b"FWS", files)?;
    if count == 0 {
        message(k,b"IMPORT FROM SD",b"Copy FM-1 .fwsc files into /IMPORT on your SD card using USB Disk or a card reader. Original files are kept.");
        return Ok(());
    }
    let mut at = 0usize;
    loop {
        clear(b"IMPORT FROM SD");
        line(1, ui::DIM, b"/IMPORT - .FWSC PACKAGES");
        unsafe { SCREEN.get() }.cards();
        let page = at / 3 * 3;
        for row in 0..3 {
            let i = page + row;
            if i >= count {
                break;
            }
            line(
                3 + row * 3,
                if i == at { ui::MINT } else { ui::TEXT },
                files[i].name(),
            );
            line(4 + row * 3, ui::DIM, b"CUSTOM FM-1 PACKAGE");
            line(5 + row * 3, ui::MINT, b"PLAY: COPY INTO M-DECK");
        }
        line(
            14,
            ui::CYAN,
            if more {
                b"FIRST 40 FILES / REC: BACK"
            } else {
                b"PLAY: IMPORT / REC: BACK"
            },
        );
        let p = press(k);
        if p & keys::REC != 0 {
            return Ok(());
        }
        if p & keys::PREV != 0 {
            at = at.saturating_sub(1);
        }
        if p & keys::NEXT != 0 {
            at = (at + 1).min(count - 1);
        }
        if p & keys::PLAY != 0 {
            clear(b"IMPORTING CUSTOM FILE");
            paint();
            import::copy(s, &files[at].file, files[at].name(), |_, _| {
                app::feed();
                kit::board::board_keys() & kit::board::KEY_RECOVERY == 0
            })?;
            message(k,b"SAVED ON SD",b"Open Downloaded in M-Deck to install. Original file and older versions were kept.");
            return Ok(());
        }
    }
}
fn send(n: &mut Net<'_>, l: &mut RadioLink, mut b: &[u8]) -> Result<()> {
    let mut last = l.now_us();
    while !b.is_empty() {
        n.service(l);
        if l.cancelled() {
            return Err("CANCELLED");
        }
        let wrote = n.server_write(b);
        if wrote > 0 {
            b = &b[wrote..];
            last = l.now_us();
        }
        if l.now_us() - last > 15_000_000 {
            return Err("SEND TIMEOUT");
        }
        l.idle();
    }
    Ok(())
}
fn decimal(mut n: u32, out: &mut [u8; 10]) -> &[u8] {
    let mut at = 10;
    loop {
        at -= 1;
        out[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    &out[at..]
}
fn reply(n: &mut Net<'_>, l: &mut RadioLink, ok: bool, body: &[u8], html: bool) -> Result<()> {
    send(
        n,
        l,
        if ok {
            b"HTTP/1.1 200 OK\r\n"
        } else {
            b"HTTP/1.1 400 Bad Request\r\n"
        },
    )?;
    send(n,l,b"Connection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Type: ")?;
    send(
        n,
        l,
        if html {
            b"text/html; charset=utf-8\r\n"
        } else {
            b"text/plain; charset=utf-8\r\n"
        },
    )?;
    send(n, l, b"Content-Length: ")?;
    let mut dec = [0; 10];
    send(n, l, decimal(body.len() as u32, &mut dec))?;
    send(n, l, b"\r\n\r\n")?;
    send(n, l, body)?;
    n.server_close();
    let until = l.now_us() + 2_000_000;
    while n.server_open() && l.now_us() < until {
        n.service(l);
        l.idle();
    }
    n.server_abort();
    Ok(())
}
#[inline(never)]
fn page_reply(n: &mut Net<'_>, l: &mut RadioLink, token: &[u8; 16]) -> Result<()> {
    let mut page = [0u8; request::PAGE.len()];
    let len = request::page(&mut page, token).ok_or("PAGE ERROR")?;
    reply(n, l, true, &page[..len], true)
}
#[inline(never)]
fn server(
    s: &mut storage::Store,
    n: &mut Net<'_>,
    l: &mut RadioLink,
    token: &[u8; 16],
) -> Result<()> {
    loop {
        if !n.listen(80) {
            return Err("LISTEN FAILED");
        }
        let mut connection = receiver::Connection::new();
        let mut last = l.now_us();
        loop {
            n.service(l);
            if l.cancelled() {
                n.server_abort();
                return Err("RECEIVE CANCELLED");
            }
            let mut bytes = [0u8; 512];
            let got = n.server_read(&mut bytes);
            if got > 0 {
                last = l.now_us();
                match connection.feed(s, &bytes[..got], token) {
                    Ok(receiver::Event::Page) => {
                        page_reply(n, l, token)?;
                        break;
                    }
                    Ok(receiver::Event::Favicon) => {
                        reply(n, l, true, b"", false)?;
                        break;
                    }
                    Ok(receiver::Event::Receiving { first: true }) => {
                        clear(b"RECEIVING CUSTOM FILE");
                        line(2, ui::TEXT, connection.name());
                        line(4, ui::DIM, b"SAVING TO SD - NOT INSTALLING");
                        line(14, ui::CYAN, b"REC: CANCEL");
                        paint();
                    }
                    Ok(receiver::Event::Saved) => {
                        // The file is durable even if the final HTTP acknowledgement is lost.
                        let _=reply(n,l,true,b"Saved on m-card. Choose Downloaded in M-Deck and confirm installation on the FM-1.",false);
                        return Ok(());
                    }
                    Ok(_) => {}
                    Err(why) => {
                        let _ = reply(n, l, false, why.as_bytes(), false);
                        if connection.uploading() {
                            return Err(why);
                        }
                        break;
                    }
                }
            } else if connection.active() && !n.server_receivable() {
                return Err("UPLOAD DISCONNECTED");
            }
            if l.now_us() - last
                > if connection.active() {
                    30_000_000
                } else {
                    180_000_000
                }
            {
                n.server_abort();
                return Err("RECEIVE TIMEOUT");
            }
            l.idle();
        }
    }
}
#[inline(never)]
fn receive(s: &mut storage::Store) -> Result<()> {
    let mut networks = wifilist::List::new();
    let mut wifi = [0u8; 4096];
    let f = s
        .volume
        .find(s.volume.root(), b"WIFI    TXT")?
        .ok_or("SET UP WIFI APP FIRST")?;
    if f.size > 4096 || !s.volume.read(&f, 0, &mut wifi[..f.size as usize]) {
        return Err("WIFI SETTINGS READ ERROR");
    }
    networks.read(&wifi[..f.size as usize]);
    if networks.count == 0 {
        return Err("SET UP WIFI APP FIRST");
    }
    clear(b"JOINING LOCAL WIFI");
    line(2, ui::DIM, b"SAME WIFI AS PHONE OR COMPUTER");
    line(14, ui::CYAN, b"REC: CANCEL");
    paint();
    let config = &networks.net[networks.in_use.min(networks.count - 1)];
    let mut radio = unsafe { net::Radio::claim() };
    let mut joined = network::Joined::default();
    if let Some(why) = radio.join_cancellable(
        config.ssid(),
        config.pass(),
        |_| app::feed(),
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
        let a = bsp::fm1_ble::rng32();
        let b = bsp::fm1_ble::rng32();
        if a == 0 || a == u32::MAX || b == a || b == 0 || b == u32::MAX {
            return Err("RANDOM SEED FAILED");
        }
        let seed = (a as u64) << 32 | b as u64;
        let mut token = [0u8; 16];
        let mut value = seed;
        for ch in &mut token {
            *ch = b'0' + (value % 10) as u8;
            value /= 10;
        }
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
        let mut url = [0; 64];
        url[..7].copy_from_slice(b"http://");
        let mut len = 7;
        for (i, byte) in ip.to_be_bytes().iter().enumerate() {
            if i > 0 {
                url[len] = b'.';
                len += 1;
            }
            let mut buf = [0; 10];
            let v = decimal(*byte as u32, &mut buf);
            url[len..len + v.len()].copy_from_slice(v);
            len += v.len();
        }
        url[len] = b'/';
        len += 1;
        clear(b"UPLOAD FIRMWARE");
        line(1, ui::DIM, b"OPEN THIS ADDRESS ON SAME WIFI");
        unsafe { SCREEN.get() }.paragraph(3, ui::CYAN, &url[..len], 36, 2, false);
        line(6, ui::TEXT, b"SELECT A .FWSC FILE UP TO 2 MIB");
        line(8, ui::DIM, b"UPLOAD SAVES TO SD ONLY");
        line(14, ui::CYAN, b"REC: STOP RECEIVING");
        paint();
        server(s, &mut net, &mut link, &token)
    })();
    link.radio.off();
    result
}
// Keep large upload locals off the browser/TLS caller stack.
#[inline(never)]
pub fn run(s: &mut storage::Store, k: &mut keys::Keys, files: &mut [kit::fat::Named; 40]) {
    loop {
        let action = crate::menu(
            k,
            b"UPLOAD FIRMWARE",
            &[b"RECEIVE OVER WIFI", b"IMPORT FROM SD", b"BACK"],
            false,
        );
        let result = match action {
            Some(0) => receive(s),
            Some(1) => sd_import(s, k, files),
            _ => break,
        };
        match result {
            Err(why) => message(k, b"CUSTOM FILE NOT SAVED", why.as_bytes()),
            Ok(()) => message(
                k,
                b"CUSTOM FILE SAVED",
                b"Open Downloaded to install. Nothing has been installed yet.",
            ),
        }
    }
}
