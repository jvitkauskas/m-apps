// SPDX-License-Identifier: MIT
//! Settings: how the card's launcher shows the apps, and its colours and theirs, kept in /MBOOT/SETTINGS.TXT
//! (kit/settings.rs). SELECT or OCT-/+ marks one, and PLAY changes it, which is saved at once. HOME leaves, and the
//! launcher reads them when it's back.
#![no_std]
mod look;
mod store;

use kit::board::{board_init, board_restore};
use kit::canvas::{self, Plain};
use kit::fat::files::Files;
use kit::platform::hal_delay_us;
use kit::settings::{Settings, Theme};
use kit::{Global, app, card, display, log, panel};

static FILES: Global<Files> = Global::new(Files::new());

kit::app!(main);

fn main(lsb_mhz: u32) -> i32 {
    let board = app::board();
    if board == 0 {
        // Its pins aren't known, so nothing is touched.
        log!("which board this is isn't known");
        return 1;
    }
    // Safety: each is taken here once, the only reference to it.
    let (canvas, files) = unsafe { (canvas::claim(), FILES.get()) };
    board_init(board == 2);
    display::init(board);

    card::open(lsb_mhz);
    let sectors = card::start_card(lsb_mhz);
    card::fast(lsb_mhz);
    let mounted = sectors != 0 && files.mount(sectors).is_ok();
    let mut settings = if mounted { store::read(files) } else { Settings::DEFAULT };
    card::close();
    let mut error = (!mounted).then_some("Can't read the card");

    panel::start(board == 2);
    panel::pressed(); // (what opened this)
    let (prev, next) = panel::prev_next();
    panel::lights(0, panel::back() | if mounted { panel::PLAY | prev | next } else { 0 });
    let mut marked = look::MENU;
    let mut show = |settings: &Settings, marked: u32, error: Option<&str>| {
        canvas::set_dark(settings.theme == Theme::Dark);
        look::draw(canvas, settings, marked, board, error);
        canvas.send_all(&mut Plain);
    };
    show(&settings, marked, error);
    loop {
        app::feed();
        hal_delay_us(5_000);
        let pressed = panel::pressed();
        if pressed & panel::back() != 0 {
            break;
        }
        if !mounted {
            continue;
        }
        let to = if pressed & prev != 0 {
            (marked + look::ROWS - 1) % look::ROWS
        } else if pressed & next != 0 {
            (marked + 1) % look::ROWS
        } else {
            panel::scrolled(marked, look::ROWS - 1)
        };
        if to != marked {
            marked = to;
        } else if pressed & panel::PLAY != 0 {
            match marked {
                look::MENU => settings.menu = settings.menu.next(),
                _ => settings.theme = settings.theme.next(),
            }
            card::open(lsb_mhz);
            let saved = store::write(files, &settings);
            card::close();
            if saved.is_err() {
                log!("the settings couldn't be written");
            }
            error = saved.is_err().then_some("Couldn't save it");
        } else {
            continue;
        }
        show(&settings, marked, error);
    }
    panel::stop();
    if sectors != 0 {
        card::open(lsb_mhz);
        card::finish();
        card::close();
    }
    board_restore();
    0
}
