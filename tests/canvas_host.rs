// SPDX-License-Identifier: MIT
//! kit::canvas on a computer: what a canvas of a few rows gives the screen, piece by piece, is what the full canvas
//! draws, for every kind of drawing there is and parts of any size and place.
use kit::canvas::{BLUE, Canvas, DIM, Face, INK, N, ORANGE, RED};

/// Every kind of drawing, with some over each edge of the screen. No marks: a piece's drawing code makes none.
fn scene<const H: usize>(c: &mut Canvas<H>) {
    let n = N as i32;
    c.clear(0, 0, n, n);
    c.fill(-5, 30, 40, 9, RED);
    c.fill(200, 225, 90, 40, BLUE);
    c.card(12, 60, 216, 70, 12, false);
    c.card(30, 70, 60, 44, 8, true);
    c.shape(-10, -10, 50, 50, 20, ORANGE, 16, 1);
    c.shape(210, 100, 60, 60, 30, BLUE, 9, 6);
    c.shape(100, 140, 7, 7, 3, INK, 16, 1);
    c.text(16, 14, Face::Big, b"Card Share, jgpqy", INK, 8);
    c.text(-9, 40, Face::Small, b"Over the left edge and all the way over the right one too", DIM, 8);
    c.text(100, 75, Face::Big, b"Scaled", RED, 13);
    c.text(100, 110, Face::Small, b"Scaled", BLUE, 5);
    let rgb: Vec<u16> = (0..31 * 37u32).map(|i| (i * 977) as u16).collect();
    let alpha: Vec<u8> = (0..(31 * 37u32).div_ceil(2)).map(|i| (i * 31) as u8).collect();
    for (x, y) in [(150, 150), (-12, 100), (225, -9), (60, 220)] {
        c.sprite(x, y, 31, 37, &rgb, &alpha);
    }
    c.draw_bar(b"A line above", DIM, b"REC LEAVE");
}

struct Random(u32);
impl Random {
    fn below(&mut self, n: i32) -> i32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as i32 % n
    }
}

fn check<const H: usize>(whole: &[[u16; N]; N]) {
    let mut c = Box::new(Canvas::<H>::new());
    let mut r = Random(H as u32);
    assert!(c.piece(&mut scene).is_none(), "nothing is marked yet");
    for round in 0..300 {
        // Some over the edges, some outside it all, and at times more than it can remember.
        let marks = if round == 0 { 1 } else if round % 50 == 0 { 40 } else { 1 + r.below(3) };
        let mut wanted = vec![false; N * N];
        for _ in 0..marks {
            let (x, y, w, h) = if round == 0 {
                (0, 0, N as i32, N as i32)
            } else {
                (r.below(280) - 20, r.below(280) - 20, r.below(120), r.below(120))
            };
            c.mark(x, y, w, h);
            for py in y.max(0)..(y + h).min(N as i32) {
                for px in x.max(0)..(x + w).min(N as i32) {
                    wanted[py as usize * N + px as usize] = true;
                }
            }
        }
        while let Some(p) = c.piece(&mut scene) {
            let (x, y, w, h) = (p.x as usize, p.y as usize, p.w as usize, p.h as usize);
            assert!(w > 0 && h > 0 && h <= H && x + w <= N && y + h <= N, "{x} {y} {w} {h}");
            assert_eq!(p.pixels.len(), 2 * w * h);
            for (i, px) in p.pixels.chunks_exact(2).enumerate() {
                let (px_x, px_y) = (x + i % w, y + i / w);
                assert_eq!(u16::from_be_bytes([px[0], px[1]]), whole[px_y][px_x], "{H} rows: ({px_x}, {px_y})");
                wanted[px_y * N + px_x] = false;
            }
        }
        assert!(!wanted.contains(&true), "{H} rows, round {round}: something marked wasn't drawn");
    }
}

fn main() {
    // Safety: the only use of the canvas.
    let full = unsafe { kit::canvas::claim() };
    scene(full);
    check::<1>(&full.fb);
    check::<16>(&full.fb);
    check::<32>(&full.fb);
    check::<37>(&full.fb);
    println!("OK");
}
