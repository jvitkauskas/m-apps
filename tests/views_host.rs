// SPDX-License-Identifier: MIT
//! Draws the launcher's three views on the computer (apps/picker/scene.rs), for tests/views_test.py and to see them:
//! views_host OUT_DIR ICON_DIR writes PPM pictures; ICON_DIR has <app>/ICON.QOI. It checks as it goes that marking
//! another app by drawing its place alone leaves the same picture as drawing all of it, and that nothing is drawn
//! outside an app's place.
#[allow(dead_code)]
#[path = "../apps/picker/qoi.rs"]
mod qoi;
#[allow(dead_code)]
#[path = "../apps/picker/scene.rs"]
mod scene;

use kit::settings::{Settings, Theme, View};
use scene::{ICON, ICON_BYTES, Layer, SIZE, Scene, Tile};

type Frame = Vec<[u8; 2]>;

const APPS: [(&str, &str, &str); 14] = [
    ("Card Share", "The card as a network drive", "share"),
    ("Files", "Play, read, move and delete files on the card", "files"),
    ("MP3 Player", "A 90s-style player for the MP3s on the card", "mp3"),
    ("Radio", "Internet radio, and recording it", "radio"),
    ("Sampler", "Record a phone or computer over USB", "sampler"),
    ("Settings", "How this menu looks", "settings"),
    ("Slots", "Swap firmware and its settings from the card", "slots"),
    ("Tone", "Two quiet tones, and the real sample rate", "tone"),
    ("Unbricker", "Revive a bricked unit over USB-C", "unbrick"),
    ("USB Disk", "The card as a USB drive", "usbdisk"),
    ("WiFi", "Networks for the apps that go online", "wifi"),
    ("A name of 24 characters..", "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW", ""),
    ("NOABOUT", "", ""),
    ("Back", "To the bootloader's menu", ""),
];

fn picture(s: &Scene) -> Frame {
    let mut f = vec![[0u8; 2]; (SIZE * SIZE) as usize];
    s.render(0, 0, SIZE, SIZE, &mut f);
    f
}

fn save(dir: &str, name: &str, f: &Frame) {
    let mut out = b"P6 240 240 255\n".to_vec();
    for p in f {
        let c = u16::from_be_bytes(*p);
        out.extend([(c >> 11 << 3) as u8, (c >> 5 << 2) as u8, (c << 3) as u8]);
    }
    std::fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
}

fn main() {
    // DARK=1 draws it all in Dark.
    kit::canvas::set_dark(std::env::var_os("DARK").is_some());
    let args: Vec<String> = std::env::args().collect();
    let (dir, icon_dir) = (&args[1], &args[2]);
    let icons: Vec<Option<[u8; ICON_BYTES]>> = APPS
        .iter()
        .map(|a| {
            let data = std::fs::read(format!("{icon_dir}/{}/ICON.QOI", a.2)).ok()?;
            let mut out = [0; ICON_BYTES];
            qoi::decode(&data, &mut out, ICON as u32).map(|_| out)
        })
        .collect();
    let tile = |i: u32| {
        let a = &APPS[i as usize];
        Tile { name: a.0.as_bytes(), about: a.1.as_bytes(), version: if a.0 == "Back" { b"" } else { b"1.4" },
            icon: icons[i as usize].as_ref(), colour: 0x4ad9, letter: a.0.as_bytes()[0] }
    };
    let count = APPS.len() as u32;
    let bar = |s: &mut Scene, view, i: u32| {
        let at = format!("HOME EXIT   {} / {}", i + 1, count - 1);
        if view == View::Icons {
            s.about_bar(APPS[i as usize].1.as_bytes(), None, format!("{at}   PLAY START").as_bytes());
        } else {
            s.bar(at.as_bytes(), b"OCT-/+ MOVE   PLAY START", b"", 0);
        }
    };
    let whole = |s: &mut Scene, view, first: u32, marked: u32| {
        let (across, down) = scene::grid(view);
        s.clear_tiles();
        for slot in 0..(across * down).min(count - first) {
            s.app(view, slot, &tile(first + slot), first + slot == marked);
        }
        if view == View::List {
            s.panel(&tile(marked));
        }
        s.more(view, first / across, (count - 1) / across + 1);
        bar(s, view, marked);
    };
    let (mut a, mut b) = (Box::new(Layer::new()), Box::new(Layer::new()));
    for view in View::ALL {
        let (across, down) = scene::grid(view);
        let shown = across * down;
        for marked in 0..count {
            let first = (marked / across + 1).saturating_sub(down) * across;
            let mut s = Scene::new(&mut a, 7);
            whole(&mut s, view, first, marked);
            let full = picture(&s);
            save(dir, &format!("{}-{marked:02}", view.name()), &full);
            // Marked from the app before, in place.
            if view != View::Tiles && marked > first {
                let mut s = Scene::new(&mut b, 7);
                whole(&mut s, view, first, marked - 1);
                let before = picture(&s);
                let places = [scene::place(view, marked - first), scene::place(view, marked - 1 - first)];
                for p in places {
                    s.clear(p);
                }
                if view == View::List {
                    s.clear(scene::PANEL);
                    s.panel(&tile(marked));
                }
                s.app(view, marked - 1 - first, &tile(marked - 1), false);
                s.app(view, marked - first, &tile(marked), true);
                bar(&mut s, view, marked);
                assert!(picture(&s) == full, "{} {marked}: marked in place, it's another picture", view.name());
                for (i, _) in before.iter().zip(&full).enumerate().filter(|(_, (x, y))| x != y) {
                    let (x, y) = (i as i32 % SIZE, i as i32 / SIZE);
                    let mut drawn = places.to_vec();
                    drawn.push([0, scene::BAR_Y, SIZE, SIZE]);
                    if view == View::List {
                        drawn.push(scene::PANEL);
                    }
                    assert!(drawn.iter().any(|p| x >= p[0] && x < p[2] && y >= p[1] && y < p[3]),
                        "{} {marked}: {x}, {y} changed outside what's drawn", view.name());
                }
            }
            // Its description slid all the way and back is as it was.
            let mut s = Scene::new(&mut a, 7);
            whole(&mut s, view, first, marked);
            let about = APPS[marked as usize].1.as_bytes();
            let over = scene::about_over(view, marked - first, about);
            if over > 0 {
                let at = s.slide(view, marked - first, about, over);
                let slid = picture(&s);
                save(dir, &format!("{}-{marked:02}-end", view.name()), &slid);
                assert!(slid.iter().zip(&full).enumerate().all(|(i, (x, y))| {
                    let (px, py) = (i as i32 % SIZE, i as i32 / SIZE);
                    x == y || px >= at[0] && px < at[2] && py >= at[1] && py < at[3]
                }));
                s.slide(view, marked - first, about, 0);
                let back = picture(&s);
                let differ = back.iter().zip(&full).filter(|(x, y)| x != y).count();
                assert!(differ == 0, "{} {marked}: {differ} pixels differ after sliding", view.name());
            }
        }
        assert!(shown <= count);
    }

    // The settings' file.
    for (menu, theme) in View::ALL.into_iter().flat_map(|v| Theme::ALL.map(|t| (v, t))) {
        let mut text = [0; 64];
        let n = Settings { menu, theme }.write(&mut text);
        assert_eq!(Settings::read(&text[..n]), Settings { menu, theme });
    }
    // A file from before themes, and one theme that isn't.
    assert_eq!(Settings::read(b"menu=tiles\r\n"), Settings { menu: View::Tiles, theme: Theme::Light });
    assert_eq!(Settings::read(b"theme=DARK\nmenu=x\ntheme=sepia"), Settings { menu: View::List, theme: Theme::Dark });
    for (text, menu) in [("", View::List), ("menu=", View::List), ("menu=grid\n", View::List), ("other=1\r\n Menu = ICONS \r\n", View::Icons),
        ("\0\u{1}=\nmenu=tiles", View::Tiles), ("menu", View::List)] {
        assert_eq!(Settings::read(text.as_bytes()).menu, menu, "{text:?}");
    }
}
