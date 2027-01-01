// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! Draws Card Share's screens on a computer, from the same code, into PPM files: share_look_host OUT_DIR.
//!
//! The app has no picture of the whole screen: it draws what changed again, a strip at a time. So each screen is drawn
//! twice: as the app does, only what changed since the screen before and in strips, and whole, on a full canvas. The two
//! have to be the same, or something that changed wasn't marked, or a strip was drawn wrong.
#[allow(dead_code)]
#[path = "../apps/share/look.rs"]
mod look;
#[allow(dead_code)]
#[path = "../apps/wifi/network.rs"]
mod network;
#[allow(dead_code)]
#[path = "../apps/wifi/wifilist.rs"]
mod wifilist;

use kit::canvas::{N, Piece};
use look::{Look, Model, State, Strip};
use std::io::Write;

type Picture = Vec<[u8; 2]>;

fn put(to: &mut Picture, p: Piece<'_>) {
    assert_eq!(p.pixels.len(), (2 * p.w * p.h) as usize);
    for (i, px) in p.pixels.chunks_exact(2).enumerate() {
        let (x, y) = (p.x as usize + i % p.w as usize, p.y as usize + i / p.w as usize);
        to[y * N + x] = [px[0], px[1]];
    }
}

struct Run {
    strip: Box<Strip>,
    look: Look,
    /// What the unit's screen would show.
    screen: Picture,
    ms: u32,
    dir: String,
}

impl Run {
    /// The next screen, ms after the last: how many bytes went to it.
    fn step(&mut self, m: &Model, ms: u32) -> usize {
        self.ms += ms;
        let mut sent = 0;
        let screen = &mut self.screen;
        self.look.pieces(&mut self.strip, m, ms, &mut |p| {
            sent += p.pixels.len();
            put(screen, p);
        });
        // Safety: the only use of the canvas at a time.
        let full = unsafe { kit::canvas::claim() };
        let mut whole = vec![[0u8; 2]; N * N];
        Look::new().pieces(full, m, self.ms, &mut |p| put(&mut whole, p));
        if let Some(i) = (0..N * N).find(|&i| whole[i] != self.screen[i]) {
            panic!("at {} ms, ({}, {}) wasn't drawn again", self.ms, i % N, i / N);
        }
        sent
    }

    fn save(&self, name: &str) {
        let mut out = b"P6 240 240 255\n".to_vec();
        for &px in &self.screen {
            let c = u16::from_be_bytes(px);
            out.extend_from_slice(&[
                ((c >> 11) << 3 | (c >> 13)) as u8,
                (((c >> 5) & 63) << 2 | ((c >> 9) & 3)) as u8,
                ((c & 31) << 3 | ((c & 31) >> 2)) as u8,
            ]);
        }
        let Ok(mut f) = std::fs::File::create(format!("{}/{name}.ppm", self.dir)) else { std::process::exit(2) };
        f.write_all(&out).unwrap();
    }
}

fn main() {
    // DARK=1 draws it all in Dark.
    kit::canvas::set_dark(std::env::var_os("DARK").is_some());
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 2 {
        std::process::exit(2);
    }
    for board in 1..=2 {
        let mut r = Run {
            strip: Box::new(Strip::new()),
            look: Look::new(),
            screen: vec![[0; 2]; N * N],
            ms: 0,
            dir: args[1].clone(),
        };
        let mut m = Model::new(board);
        let mut show = |m: &Model, ms: u32, name: &str| {
            let sent = r.step(m, ms);
            if !name.is_empty() {
                r.save(&format!("{board}-{name}"));
            }
            sent
        };
        assert_eq!(show(&m, 0, "00-starting"), 2 * N * N);
        assert_eq!(show(&m, 1000, ""), 0, "nothing changed");

        m.ssid[..9].copy_from_slice(b"Home WiFi");
        m.state = State::Joining;
        for step in network::STEP_RADIO..=network::STEP_ADDRESS {
            m.step = step;
            show(&m, 0, &format!("01-joining-{step}"));
        }
        m.state = State::Serving;
        m.ip = 0xc0a8_012a;
        show(&m, 0, "02-ready");
        m.clients = 1;
        show(&m, 50, "03-connected");
        m.read_kbs = 1;
        assert_eq!(show(&m, 50, ""), 0, "a drive asked after now and then isn't being read");
        (m.read_kbs, m.read_kb) = (61, 12 * 1024 + 700);
        show(&m, 50, "04-reading");
        let mut most = 0;
        for _ in 0..40 {
            most = most.max(show(&m, 50, ""));
        }
        // What moves is all that's sent while nothing else changes.
        assert!(most <= 4096, "{most} bytes");
        (m.read_kbs, m.write_kbs, m.written_kb) = (4, 234, 3 * 1024 * 1024 + 300 * 1024);
        show(&m, 50, "05-writing");
        for _ in 0..40 {
            show(&m, 50, "");
        }
        (m.read_kbs, m.write_kbs) = (0, 0);
        show(&m, 50, "06-connected-after");
        m.state = State::Leaving;
        show(&m, 50, "07-leaving");

        // The longest there are.
        m = Model { state: State::Serving, ip: 0xffff_ffff, clients: 2, ..Model::new(board) };
        m.ssid[..32].copy_from_slice(b"WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW");
        (m.read_kbs, m.read_kb, m.written_kb) = (u32::MAX, u32::MAX, u32::MAX);
        show(&m, 50, "08-longest-connected");
        m.clients = 0;
        show(&m, 50, "09-longest-ready");

        m = Model::new(board);
        let name = "Sam\u{2019}s iPhone".as_bytes();
        m.ssid[..name.len()].copy_from_slice(name);
        for (i, (state, why)) in [
            (State::Failed, "Wrong password"),
            (State::Failed, "Not WPA2: can't join it"),
            (State::Again, "Not heard here"),
            (State::Again, "Sent away by the router"),
            (State::Again, "Address offered, then lost"),
            (State::Again, "No answer about an address"),
        ]
        .into_iter()
        .enumerate()
        {
            (m.state, m.why) = (state, why);
            show(&m, 50, &format!("10-failed-{i}"));
        }
        for (state, name) in [
            (State::NoCard, "11-no-card"),
            (State::NotFat, "12-not-fat"),
            (State::NoNetworks, "13-no-networks"),
        ] {
            m.state = state;
            show(&m, 50, name);
        }
    }
    println!("OK");
}
