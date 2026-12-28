// SPDX-License-Identifier: MIT
//! The Settings app on the computer: settings_host look OUT_DIR draws its screen, and settings_host card IMAGE writes
//! and reads its file on a blank FAT32 image.
#[path = "../apps/settings/look.rs"]
mod look;
#[path = "../apps/settings/store.rs"]
mod store;

use kit::canvas;
use kit::fat::files::Files;
use kit::settings::{FILE, Settings, Theme, View};

fn main() {
    // DARK=1 draws it all in Dark.
    kit::canvas::set_dark(std::env::var_os("DARK").is_some());
    let args: Vec<String> = std::env::args().collect();
    if args[1] == "look" {
        // Safety: the only use of it.
        let c = unsafe { canvas::claim() };
        for board in [1, 2] {
            for (menu, error) in
                View::ALL.map(|v| (v, None)).into_iter().chain([(View::List, Some("Can't read the card")), (View::List, Some("Couldn't save it"))])
            {
                let dark = canvas::dark();
                let s = Settings { menu, theme: if dark { Theme::Dark } else { Theme::Light } };
                look::draw(c, &s, u32::from(menu == View::Tiles), board, error);
                let mut out = b"P6 240 240 255\n".to_vec();
                for &p in c.fb.as_flattened() {
                    out.extend([(p >> 11 << 3) as u8, (p >> 5 << 2) as u8, (p << 3) as u8]);
                }
                let name = error.map_or(menu.name(), |e| if e.starts_with("Can't") { "read" } else { "save" });
                std::fs::write(format!("{}/{board}-{name}.ppm", args[2]), out).unwrap();
            }
        }
        return;
    }
    let image = std::fs::read(&args[2]).unwrap().leak();
    let sectors = (image.len() / 512) as u32;
    kit::card::attach(image);
    let mut files = Box::new(Files::new());
    files.mount(sectors).unwrap();
    // Without /MBOOT it isn't made up.
    assert!(store::write(&mut files, &Settings::DEFAULT).is_err());
    files.create("MBOOT", true).ok().unwrap();
    assert_eq!(store::read(&mut files), Settings::DEFAULT);
    for menu in [View::Tiles, View::List, View::Icons, View::List] {
        store::write(&mut files, &Settings { menu, theme: Theme::Dark }).ok().unwrap();
        let mut again = Box::new(Files::new());
        again.mount(sectors).unwrap();
        assert_eq!(store::read(&mut again), Settings { menu, theme: Theme::Dark });
    }
    // A longer file someone else wrote is cut to what's written.
    files.write(FILE, 0, &[b'x'; 900]).ok().unwrap();
    store::write(&mut files, &Settings { menu: View::Tiles, theme: Theme::Light }).ok().unwrap();
    assert_eq!(files.info(FILE).ok().unwrap().size, 25);
}
