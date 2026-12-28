// SPDX-License-Identifier: MIT
//! The Settings app's screen: a card for each setting, with what it's set to and what that means. It only draws into
//! the canvas, so it also builds on a computer (tests/settings_host.rs).
use kit::canvas::{BLUE, Canvas, DIM, Face, INK, N, RED, text_w};
use kit::settings::{Settings, View};

fn about(view: View) -> &'static [u8] {
    match view {
        View::Icons => b"Nine apps at a time",
        View::List => b"Six at a time, and what one does",
        View::Tiles => b"Three at a time, and what each does",
    }
}

/// All of it, marked to be sent. `error` is why it couldn't be saved.
pub fn draw(c: &mut Canvas, s: &Settings, board: u32, error: Option<&str>) {
    let n = N as i32;
    c.clear(0, 0, n, n);
    c.text(16, 10, Face::Big, b"Settings", INK, 10);
    c.card(8, 42, n - 16, 56, 12, true);
    c.text(20, 51, Face::Big, b"Menu", INK, 8);
    let value = s.menu.name().as_bytes();
    c.text(n - 20 - text_w(Face::Big, value, 8), 51, Face::Big, value, BLUE, 8);
    c.text(20, 72, Face::Small, about(s.menu), DIM, 8);
    let (exit, change): (&[u8], &[u8]) =
        if board == 2 { (b"SEQ REC EXIT", b"SEQ PLAY CHANGE") } else { (b"HOME EXIT", b"PLAY CHANGE") };
    match error {
        Some(e) => c.bar(e.as_bytes(), RED, exit),
        None => c.bar(exit, DIM, change),
    }
    c.forget();
    c.mark(0, 0, n, n);
}
