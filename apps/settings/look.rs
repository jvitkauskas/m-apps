// SPDX-License-Identifier: MIT
//! The Settings app's screen: a card for each setting, with what it's set to and what that means. It only draws into
//! the canvas, so it also builds on a computer (tests/settings_host.rs).
use kit::canvas::{BLUE, Canvas, DIM, Face, INK, N, RED, text_w};
use kit::settings::{Settings, Theme, View};

/// The rows, from the top.
pub const MENU: u32 = 0;
pub const THEME: u32 = 1;
pub const ROWS: u32 = 2;

fn view_about(view: View) -> &'static [u8] {
    match view {
        View::Icons => b"Nine apps at a time",
        View::List => b"Six at a time, and what one does",
        View::Tiles => b"Three at a time, and what each does",
    }
}

fn row(c: &mut Canvas, at: u32, marked: u32, name: &[u8], value: &str, about: &[u8]) {
    let (n, y) = (N as i32, 42 + at as i32 * 66);
    c.card(8, y, n - 16, 56, 12, at == marked);
    c.text(20, y + 9, Face::Big, name, INK, 8);
    let value = value.as_bytes();
    c.text(n - 20 - text_w(Face::Big, value, 8), y + 9, Face::Big, value, BLUE, 8);
    c.text(20, y + 30, Face::Small, about, DIM, 8);
}

/// All of it, marked to be sent. `error` is why it couldn't be saved.
pub fn draw(c: &mut Canvas, s: &Settings, marked: u32, board: u32, error: Option<&str>) {
    let n = N as i32;
    c.clear(0, 0, n, n);
    c.text(16, 10, Face::Big, b"Settings", INK, 10);
    row(c, MENU, marked, b"Menu", s.menu.name(), view_about(s.menu));
    let theme: &[u8] = if s.theme == Theme::Dark { b"Black, for the menu and its apps" } else { b"White, for the menu and its apps" };
    row(c, THEME, marked, b"Theme", s.theme.name(), theme);
    let (exit, keys): (&[u8], &[u8]) = if board == 2 {
        (b"SEQ REC EXIT", b"< > MOVE   SEQ PLAY CHANGE")
    } else {
        (b"HOME EXIT", b"OCT-/+ MOVE   PLAY CHANGE")
    };
    match error {
        Some(e) => c.bar(e.as_bytes(), RED, exit),
        None => c.bar(exit, DIM, keys),
    }
    c.forget();
    c.mark(0, 0, n, n);
}
