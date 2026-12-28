// SPDX-License-Identifier: MIT
//! The launcher's screen: a light background, bubbles rising behind everything, and a layer of tiles and text over
//! them. Only the bubbles move, so a frame redraws just the rectangles they pass through. It draws into memory only, so
//! it also builds on a computer (tests/scene_host.rs).
use kit::canvas::{self, BLUE, DIM, FAINT, INK, LINE, PAPER, WORDMARK, tone};
use kit::font::{FONT_B, FONT_XS, Font};
use kit::settings::View;

pub const SIZE: i32 = 240;
const N: i32 = SIZE;
const PIXELS: usize = (N * N) as usize;
pub const ICON: usize = 44;
/// An icon's pixels: ICON x ICON, RGBA.
pub const ICON_BYTES: usize = ICON * ICON * 4;
pub const BAR_Y: i32 = 200;
pub const RED: u16 = 0xc8a4;

/// r, g, b out of 255 to RGB565
const fn rgb(r: u32, g: u32, b: u32) -> u16 {
    ((r & 0xf8) << 8 | (g & 0xfc) << 3 | b >> 3) as u16
}
const BUBBLES: usize = 12;
const TILE_X: i32 = 8;
const TILE_W: i32 = 224;
const TILE_H: i32 = 56;
const TILE_Y0: i32 = 10;
const TILE_STEP: i32 = 62;
const TILE_R: i32 = 12;
/// Icons' cells, three across, and List's rows, with the panel under them. SCROLL_X is where both say how far down
/// the menu they are.
const CELL_X: i32 = 6;
const CELL_Y: i32 = 3;
const CELL_W: i32 = 76;
const CELL_H: i32 = 65;
const ROW_Y: i32 = 4;
const ROW_H: i32 = 23;
const ROW_ICON: i32 = 18;
const PANEL_Y: i32 = 145;
const PANEL_H: i32 = 51;
const PANEL_ICON: i32 = 36;
const SCROLL_X: i32 = 235;
/// The bar's text in Icons.
const LINE_X: i32 = 12;
const LINE_W: i32 = N - 2 * LINE_X;

/// How many a view shows at once: across and down.
pub fn grid(view: View) -> (u32, u32) {
    match view {
        View::Icons => (3, 3),
        View::List => (1, 6),
        View::Tiles => (1, 3),
    }
}

/// The layer: RGB565 colour and alpha out of 16 for each pixel, 3 bytes of RAM a pixel in all. Plain numbers only, so
/// it can be in RAM that holds whatever was there.
#[repr(C)]
pub struct Layer {
    colour: [u16; PIXELS],
    alpha: [u8; PIXELS],
}

impl Layer {
    /// For the tests on this computer: the launcher's is in the apps' slot.
    #[allow(dead_code)]
    pub const fn new() -> Layer {
        Layer { colour: [0; PIXELS], alpha: [0; PIXELS] }
    }
}

/// What a tile shows. icon: ICON x ICON RGBA pixels, or None for a letter on a colour.
pub struct Tile<'a> {
    pub name: &'a [u8],
    pub about: &'a [u8],
    pub version: &'a [u8],
    pub icon: Option<&'a [u8; ICON_BYTES]>,
    pub colour: u16,
    pub letter: u8,
}

#[derive(Clone, Copy)]
struct Bubble {
    x: i32,
    y: i32,
    r: i32,
    speed: i32,
    phase: i32,
    ox: i32,
    oy: i32,
}

pub struct Scene<'a> {
    layer: &'a mut Layer,
    bubbles: [Bubble; BUBBLES],
    seed: u32,
    /// Text is drawn from this column to before that one.
    clip: (i32, i32),
}

// ---- colour ----

#[inline(always)]
fn mix(under: u16, over: u16, a: u32, of: u32) -> u16 {
    let (r, g, b) = (u32::from(under >> 11), u32::from(under >> 5) & 63, u32::from(under) & 31);
    let (rr, gg, bb) = (u32::from(over >> 11), u32::from(over >> 5) & 63, u32::from(over) & 31);
    let r = (r * (of - a) + rr * a + of / 2) / of;
    let g = (g * (of - a) + gg * a + of / 2) / of;
    let b = (b * (of - a) + bb * a + of / 2) / of;
    (r << 11 | g << 5 | b) as u16
}

// ---- shapes, by signed distance in 1/16 pixel ----

fn isqrt(mut v: u32) -> u32 {
    let (mut r, mut bit) = (0u32, 1u32 << 30);
    while bit > v {
        bit >>= 2;
    }
    while bit != 0 {
        if v >= r + bit {
            v -= r + bit;
            r = (r >> 1) + bit;
        } else {
            r >>= 1;
        }
        bit >>= 2;
    }
    r
}

/// the distance from pixel px, py's centre to a rounded rectangle's edge, negative inside
#[allow(clippy::too_many_arguments)]
fn distance(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, r: i32) -> i32 {
    let (qx, qy) = (px * 16 + 8 - (x * 16 + w * 8), py * 16 + 8 - (y * 16 + h * 8));
    let qx = qx.abs() - (w * 8 - r * 16);
    let qy = qy.abs() - (h * 8 - r * 16);
    // beside a straight edge, or inside
    if qx <= 0 || qy <= 0 {
        return qx.max(qy) - r * 16;
    }
    isqrt((qx * qx + qy * qy) as u32) as i32 - r * 16
}

/// how much of a pixel at distance d is covered, out of 16, with an edge soft pixels wide
fn cover(d: i32, soft: i32) -> u32 {
    let f = soft * 16;
    let a = (f / 2 - d) * 16 / f;
    a.clamp(0, 16) as u32
}

// ---- text ----

/// the width of s at scale/8
fn text_w(f: &Font, s: &[u8], scale: i32) -> i32 {
    let w: i32 = s.iter().map(|&c| i32::from(f.adv[f.glyph(c)])).sum();
    w * scale / 8
}

/// a glyph's alpha, 0..15, at gx, gy of its lit box, and 0 outside it
fn lit(rows: &[u8], w: i32, h: i32, gx: i32, gy: i32) -> u32 {
    if gx < 0 || gy < 0 || gx >= w || gy >= h {
        return 0;
    }
    let a = u32::from(rows[(gy * ((w + 1) / 2) + gx / 2) as usize]);
    if gx & 1 != 0 { a & 15 } else { a >> 4 }
}

/// Up to 60 bytes of a string, as fit() makes it.
pub struct Fitted {
    bytes: [u8; 64],
    n: usize,
}

impl Fitted {
    fn get(&self) -> &[u8] {
        &self.bytes[..self.n]
    }
}

/// s cut to fit w, ending in "..."
fn fit(f: &Font, s: &[u8], w: i32) -> Fitted {
    let mut out = Fitted { bytes: [0; 64], n: s.len().min(60) };
    out.bytes[..out.n].copy_from_slice(&s[..out.n]);
    if text_w(f, out.get(), 8) <= w {
        return out;
    }
    while out.n > 0 && text_w(f, out.get(), 8) + text_w(f, b"...", 8) > w {
        out.n -= 1;
    }
    while out.n > 0 && out.bytes[out.n - 1] == b' ' {
        out.n -= 1;
    }
    out.bytes[out.n..out.n + 3].copy_from_slice(b"...");
    out.n += 3;
    out
}

/// As many of s's words as fit w, or as many characters when not even one word does: how many bytes.
fn first_line(f: &Font, s: &[u8], w: i32) -> usize {
    let (mut n, mut words) = (0, 0);
    while n < s.len() && text_w(f, &s[..n + 1], 8) <= w {
        n += 1;
        if n == s.len() || s[n] == b' ' {
            words = n;
        }
    }
    if words != 0 { words } else { n.max(1).min(s.len()) }
}

// ---- the background ----

const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// near white at the top, a cool pale blue-grey at the bottom, dithered; black in Dark
fn back(x: i32, y: i32) -> u16 {
    if canvas::dark() {
        return 0;
    }
    let d = u32::from(BAYER[((y & 3) * 4 + (x & 3)) as usize]);
    let y = y as u32;
    let r = 246 - y * 22 / N as u32 + d / 2;
    let g = 248 - y * 16 / N as u32 + d / 4;
    let b = 252 - y * 6 / N as u32 + d / 2;
    (r.min(255) >> 3 << 11 | g.min(255) >> 2 << 5 | b.min(255) >> 3) as u16
}

// ---- bubbles ----

/// -8..8, a period of 64 steps
fn sway(p: i32) -> i32 {
    const Q: [i8; 16] = [0, 1, 2, 2, 3, 4, 5, 5, 6, 6, 7, 7, 7, 8, 8, 8];
    let p = (p & 63) as usize;
    i32::from(if p < 16 {
        Q[p]
    } else if p < 32 {
        Q[31 - p]
    } else if p < 48 {
        -Q[p - 32]
    } else {
        -Q[63 - p]
    })
}

/// a bubble over colour c at x, y: a faint body, a stronger rim, a soft edge, a highlight up and to the left
fn bubble_px(mut c: u16, b: &Bubble, x: i32, y: i32) -> u16 {
    let (dx, dy, r) = (2 * (x - (b.x >> 4)) + 1, 2 * (y - (b.y >> 4)) + 1, b.r);
    // in half pixels
    let (d2, r2) = (dx * dx + dy * dy, 4 * r * r);
    if d2 >= r2 {
        return c;
    }
    // 0 centre .. 63 edge
    let t = (d2 * 64 / r2) as u32;
    let a = if t < 36 {
        4
    } else if t < 58 {
        4 + (t - 36) * 12 / 22
    } else {
        16 - (t - 58) * 3
    };
    c = mix(c, rgb(110, 170, 236), a, 32);
    // the highlight: an ellipse 0.38r by 0.24r, its centre at -0.4r, -0.42r
    let u = (dx * 50 + 80 * r) * 100 / (76 * r);
    let v = (dy * 50 + 84 * r) * 100 / (48 * r);
    let e = u * u + v * v;
    if e < 10000 {
        let k = ((10000 - e) * 26 / 10000) as u32;
        c = mix(c, 0xffff, k.min(20), 32);
    }
    c
}

/// Where the bar says which app is marked: left, top, right and bottom, so as to draw that alone again.
pub const BAR_AT: [i32; 4] = [N * 2 / 5, BAR_Y + 4, N, BAR_Y + 21];

/// What an app's place covers, left, top, right and bottom, so as to draw it again: a tile's with its shadow and glow,
/// which can reach the next one's. The others keep to their own.
pub fn place(view: View, slot: u32) -> [i32; 4] {
    let slot = slot as i32;
    match view {
        View::Icons => {
            let (x, y) = (CELL_X + slot % 3 * CELL_W, CELL_Y + slot / 3 * CELL_H);
            [x, y, x + CELL_W, y + CELL_H]
        }
        View::List => [0, ROW_Y + slot * ROW_H, SCROLL_X, ROW_Y + (slot + 1) * ROW_H],
        View::Tiles => {
            let y = TILE_Y0 + slot * TILE_STEP;
            [0, (y - 8).max(0), N, (y + TILE_H + 10).min(BAR_Y)]
        }
    }
}

/// List's panel, as place() has the rest.
pub const PANEL: [i32; 4] = [0, PANEL_Y - 3, N, BAR_Y];

/// Where the marked app's description is on one line, left, top and width: it slides there if it's longer. List has
/// two lines for it.
fn about_at(view: View, slot: u32) -> Option<(i32, i32, i32)> {
    match view {
        View::Icons => Some((LINE_X, BAR_Y + 5, LINE_W)),
        View::List => None,
        View::Tiles => Some((TILE_X + 60, TILE_Y0 + slot as i32 * TILE_STEP + 30, TILE_W - 68)),
    }
}

/// How much further than its place the marked app's description goes: how far to slide it.
pub fn about_over(view: View, slot: u32, about: &[u8]) -> i32 {
    about_at(view, slot).map_or(0, |(_, _, w)| (text_w(&FONT_XS, about, 8) - w).max(0))
}

/// How much of the bar's white there is over the background: none in Dark.
fn bar_alpha() -> u32 {
    if canvas::dark() { 0 } else { 9 }
}

// ---- the scene ----

impl<'a> Scene<'a> {
    /// seed: where the bubbles start.
    pub fn new(layer: &'a mut Layer, seed: u32) -> Scene<'a> {
        layer.alpha.fill(0);
        let none = Bubble { x: 0, y: 0, r: 0, speed: 0, phase: 0, ox: 0, oy: 0 };
        let mut s = Scene { layer, bubbles: [none; BUBBLES], seed, clip: (0, N) };
        for i in 0..BUBBLES {
            s.spawn(i, true);
        }
        s
    }

    fn rnd(&mut self, n: u32) -> u32 {
        self.seed = self.seed.wrapping_mul(1103515245).wrapping_add(12345);
        (self.seed >> 16) % n
    }

    /// x and y in 1/16 pixel
    fn spawn(&mut self, i: usize, anywhere: bool) {
        let r = 5 + self.rnd(20) as i32;
        let x = (self.rnd(N as u32) as i32) << 4;
        let y = (if anywhere { self.rnd(N as u32) as i32 } else { N + r + 1 }) << 4;
        // the small ones a little faster
        let speed = 5 + self.rnd(8) as i32 + (26 - r) / 3;
        let phase = self.rnd(64) as i32;
        self.bubbles[i] = Bubble { x, y, r, speed, phase, ox: x >> 4, oy: y >> 4 };
    }

    /// colour c at alpha a (0..16) over the layer at i. Out of line: five places call it, and inlined it's 100 bytes.
    #[inline(never)]
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn over(&mut self, i: usize, c: u16, a: u32) {
        if a == 0 {
            return;
        }
        let a = a.min(16);
        let under = u32::from(self.layer.alpha[i]);
        if under == 0 || a == 16 {
            self.layer.colour[i] = c;
            self.layer.alpha[i] = a as u8;
            return;
        }
        // straight alpha: the colour weighted by what shows of each
        let out = a + under * (16 - a) / 16;
        self.layer.colour[i] = mix(self.layer.colour[i], c, a * 16 / out, 16);
        self.layer.alpha[i] = out as u8;
    }

    /// colour c at alpha a (0..16) over the layer from i to end
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn over_row(&mut self, i: usize, end: usize, c: u16, a: u32) {
        if a == 0 || i >= end {
            return;
        }
        let c = tone(c);
        if a >= 16 {
            self.layer.colour[i..end].fill(c);
            self.layer.alpha[i..end].fill(16);
            return;
        }
        for i in i..end {
            self.over(i, c, a);
        }
    }

    /// a rounded rectangle in colour c at alpha a, its edge soft pixels wide; ring > 0 draws only a band that wide
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    #[allow(clippy::too_many_arguments)]
    fn shape(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, c: u16, a: u32, soft: i32, ring: i32) {
        let (c, m) = (tone(c), soft / 2 + 1);
        let alpha = |px: i32, py: i32| {
            let d = distance(px, py, x, y, w, h, r);
            let mut k = cover(d, soft);
            if ring != 0 && k != 0 {
                k = k * (16 - cover(d + ring * 16, soft)) / 16;
            }
            a * k / 16
        };
        let (left, right) = ((x - m).max(0), (x + w + m).min(N));
        // Between the corners a row is all one alpha, if the corners are bigger than the edge is soft: only the rows'
        // distance counts there, or it's so far inside that it's covered whole.
        let (from, to) = if (r - ring) * 2 >= soft {
            let from = (x + r).max(left);
            (from, (x + w - r).min(right).max(from))
        } else {
            (right, right)
        };
        for py in (y - m).max(0)..(y + h + m).min(N) {
            let row = py * N;
            for px in (left..from).chain(to..right) {
                self.over((row + px) as usize, c, alpha(px, py));
            }
            if from < to {
                self.over_row((row + from) as usize, (row + to) as usize, c, alpha((from + to) / 2, py));
            }
        }
    }

    /// A soft shadow, which black has none of.
    fn shadow(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, a: u32) {
        if !canvas::dark() {
            self.shape(x, y, w, h, r, rgb(30, 50, 80), a, 10, 0);
        }
    }

    /// s with the pen at x and the face's top at y, scale/8 times its size, smoothed when scaled: the pen after it
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn text(&mut self, x: i32, y: i32, f: &Font, s: &[u8], c: u16, scale: i32) -> i32 {
        let c = tone(c);
        let mut pen = x * 8;
        for &ch in s {
            let gi = f.glyph(ch);
            let gd = &f.data[usize::from(f.off[gi])..];
            let (w, h) = (i32::from(f.bw[gi]), i32::from(gd[2]));
            let wide = i32::from(f.adv[gi]) * scale;
            if pen / 8 >= self.clip.1 || (pen + wide) / 8 + 4 < self.clip.0 {
                pen += wide;
                continue;
            }
            let rows = &gd[3..];
            let bx = (pen + (i32::from(gd[0]) - i32::from(f.pad)) * scale) / 8;
            let by = y + i32::from(gd[1]) * scale / 8;
            let (ow, oh) = ((w * scale + 7) / 8 + 1, (h * scale + 7) / 8 + 1);
            for oy in 0..oh {
                for ox in 0..ow {
                    let a = if scale == 8 {
                        lit(rows, w, h, ox, oy)
                    } else {
                        // where the pixel's centre falls in the glyph, in 1/16, and the four around it
                        let (sx, sy) = ((2 * ox + 1) * 64 / scale - 8, (2 * oy + 1) * 64 / scale - 8);
                        let (mut gx, mut gy, mut fx, mut fy) = (sx >> 4, sy >> 4, sx & 15, sy & 15);
                        if sx < 0 {
                            (gx, fx) = (-1, sx + 16);
                        }
                        if sy < 0 {
                            (gy, fy) = (-1, sy + 16);
                        }
                        let (fx, fy) = (fx as u32, fy as u32);
                        let top = lit(rows, w, h, gx, gy) * (16 - fx) + lit(rows, w, h, gx + 1, gy) * fx;
                        let bottom = lit(rows, w, h, gx, gy + 1) * (16 - fx) + lit(rows, w, h, gx + 1, gy + 1) * fx;
                        (top * (16 - fy) + bottom * fy) >> 8
                    };
                    let (px, py) = (bx + ox, by + oy);
                    if a != 0 && (self.clip.0..self.clip.1).contains(&px) && (0..N).contains(&py) {
                        self.over((py * N + px) as usize, c, (a * 17 + 8) >> 4);
                    }
                }
            }
            pen += wide;
        }
        pen / 8
    }

    /// The tiles' part of the layer, cleared.
    pub fn clear_tiles(&mut self) {
        self.layer.alpha[..(BAR_Y * N) as usize].fill(0);
    }

    /// One place cleared, for a view whose places keep to their own.
    pub fn clear(&mut self, [x0, y0, x1, y1]: [i32; 4]) {
        for y in y0..y1 {
            self.layer.alpha[(y * N + x0) as usize..(y * N + x1) as usize].fill(0);
        }
    }

    /// An app's icon, s pixels each way: as it is, or made smaller by averaging.
    fn icon(&mut self, x: i32, y: i32, s: i32, t: &Tile<'_>) {
        let r = s / 4;
        if let Some(icon) = t.icon {
            let from = |i: i32| (i * ICON as i32 / s) as usize;
            for j in 0..s {
                for i in 0..s {
                    let (mut sum, mut alpha, mut n) = ([0u32; 3], 0, 0);
                    for row in from(j)..from(j + 1) {
                        for p in icon[4 * (row * ICON + from(i))..4 * (row * ICON + from(i + 1))].chunks_exact(4) {
                            let a = u32::from(p[3]);
                            for (sum, &c) in sum.iter_mut().zip(p) {
                                *sum += u32::from(c) * a;
                            }
                            (alpha, n) = (alpha + a, n + 1);
                        }
                    }
                    if alpha == 0 {
                        continue;
                    }
                    let a = (alpha / n * cover(distance(x + i, y + j, x, y, s, s, r), 1) + 127) / 255;
                    let c = rgb(sum[0] / alpha, sum[1] / alpha, sum[2] / alpha);
                    self.over(((y + j) * N + x + i) as usize, c, a);
                }
            }
            return;
        }
        let (rr, gg, bb) = (u32::from(t.colour >> 11) << 3, (u32::from(t.colour >> 5) & 63) << 2, (u32::from(t.colour) & 31) << 3);
        for j in 0..s {
            // lighter at the top
            let k = (s - j) as u32 * 3;
            let c = rgb(rr + (255 - rr) * k / 400, gg + (255 - gg) * k / 400, bb + (255 - bb) * k / 400);
            for i in 0..s {
                self.over(((y + j) * N + x + i) as usize, c, cover(distance(x + i, y + j, x, y, s, s, r), 1));
            }
        }
        // a gloss on the top half
        self.shape(x + s / 22, y + s / 22, s - s / 11, s / 2 - 3, r - s / 22, 0xffff, 4, 2, 0);
        let letter = [t.letter];
        let scale = s * 18 / ICON as i32;
        self.text(x + s / 2 - text_w(&FONT_B, &letter, scale) / 2, y + s * 7 / 44, &FONT_B, &letter, 0xffff, scale);
    }

    /// An app in its place, marked or not. Its place is clear.
    pub fn app(&mut self, view: View, slot: u32, t: &Tile<'_>, marked: bool) {
        match view {
            View::Icons => self.cell(slot, t, marked),
            View::List => self.row(slot, t, marked),
            View::Tiles => self.tile(slot, t, marked),
        }
    }

    fn cell(&mut self, slot: u32, t: &Tile<'_>, marked: bool) {
        let [x, y, ..] = place(View::Icons, slot);
        if marked {
            self.shape(x + 1, y + 1, CELL_W - 2, CELL_H - 2, TILE_R, PAPER, 15, 1, 0);
            self.shape(x + 1, y + 1, CELL_W - 2, CELL_H - 2, TILE_R, BLUE, 16, 1, 2);
        }
        self.icon(x + (CELL_W - ICON as i32) / 2, y + 4, ICON as i32, t);
        let name = fit(&FONT_XS, t.name, CELL_W - 8);
        self.text(x + (CELL_W - text_w(&FONT_XS, name.get(), 8)) / 2, y + 48, &FONT_XS, name.get(), INK, 8);
    }

    fn row(&mut self, slot: u32, t: &Tile<'_>, marked: bool) {
        let y = place(View::List, slot)[1];
        if marked {
            self.shape(TILE_X, y, TILE_W, ROW_H - 1, 6, BLUE, 16, 1, 0);
        }
        self.icon(TILE_X + 6, y + 2, ROW_ICON, t);
        let name = fit(&FONT_B, t.name, TILE_W - 40);
        self.text(TILE_X + 32, y + 2, &FONT_B, name.get(), if marked { 0xffff } else { INK }, 8);
    }

    /// List's panel, which is clear: what the marked app is.
    pub fn panel(&mut self, t: &Tile<'_>) {
        let (x, y, w, h) = (TILE_X, PANEL_Y, TILE_W, PANEL_H);
        self.shape(x, y, w, h, TILE_R, PAPER, 15, 1, 0);
        self.shape(x, y, w, h, TILE_R, LINE, 16, 1, 1);
        self.icon(x + 8, y + (h - PANEL_ICON) / 2, PANEL_ICON, t);
        let (left, room) = (x + 52, w - 60);
        // The name and one line or two, in the middle.
        let n = first_line(&FONT_XS, t.about, room);
        let rest = t.about[n..].trim_ascii_start();
        let top = y + if t.about.is_empty() { 16 } else if rest.is_empty() { 8 } else { 1 };
        let vw = text_w(&FONT_XS, t.version, 8);
        let after = self.text(left, top, &FONT_B, fit(&FONT_B, t.name, room - vw - 6).get(), INK, 8);
        self.text(after + 6, top + 1, &FONT_XS, t.version, FAINT, 8);
        self.text(left, top + 18, &FONT_XS, &t.about[..n], DIM, 8);
        self.text(left, top + 32, &FONT_XS, fit(&FONT_XS, rest, room).get(), DIM, 8);
    }

    /// The marked app's description slid this far to the left, or cut to fit at 0: what to draw again.
    pub fn slide(&mut self, view: View, slot: u32, about: &[u8], by: i32) -> [i32; 4] {
        let Some((x, y, w)) = about_at(view, slot) else { return [0; 4] };
        let at = [x, y, x + w, y + i32::from(FONT_XS.h)];
        // What's behind it: a marked tile, or the bar.
        let (alpha, colour) = if view == View::Tiles { (15, DIM) } else { (bar_alpha(), INK) };
        self.clear(at);
        for row in at[1]..at[3] {
            self.over_row((row * N + x) as usize, (row * N + x + w) as usize, PAPER, alpha);
        }
        self.clip = (x, x + w);
        if by == 0 {
            self.text(x, y, &FONT_XS, fit(&FONT_XS, about, w).get(), colour, 8);
        } else {
            self.text(x - by, y, &FONT_XS, about, colour, 8);
        }
        self.clip = (0, N);
        at
    }

    /// Tile 0..2 from the top, marked or not.
    fn tile(&mut self, slot: u32, t: &Tile<'_>, selected: bool) {
        let (x, y, w, h) = (TILE_X, TILE_Y0 + slot as i32 * TILE_STEP, TILE_W, TILE_H);
        // shadow
        self.shadow(x, y + 3, w, h, TILE_R, if selected { 5 } else { 3 });
        if selected {
            // glow
            self.shape(x - 3, y - 3, w + 6, h + 6, TILE_R + 3, BLUE, 6, 8, 0);
        }
        self.shape(x, y, w, h, TILE_R, PAPER, if selected { 15 } else { 12 }, 1, 0);
        self.shape(x, y, w, h, TILE_R, if selected { BLUE } else { LINE }, 16, 1, if selected { 2 } else { 1 });
        self.icon(x + 7, y + 6, ICON as i32, t);
        let vw = if t.version.is_empty() { 0 } else { text_w(&FONT_XS, t.version, 8) };
        self.text(x + 60, y + 9, &FONT_B, fit(&FONT_B, t.name, w - 70 - vw).get(), INK, 8);
        if vw != 0 {
            self.text(x + w - 10 - vw, y + 10, &FONT_XS, t.version, FAINT, 8);
        }
        if !t.about.is_empty() {
            self.text(x + 60, y + 30, &FONT_XS, fit(&FONT_XS, t.about, w - 68).get(), DIM, 8);
        }
    }

    /// Which rows are showing, of how many, when that isn't all: small marks above and below the tiles, or a bar beside
    /// the others.
    pub fn more(&mut self, view: View, first: u32, rows: u32) {
        let shown = grid(view).1;
        let (above, below) = (first > 0, first + shown < rows);
        if view != View::Tiles {
            if above || below {
                let (y, h) = (6, if view == View::Icons { BAR_Y - 12 } else { ROW_H * shown as i32 - 4 });
                let part = |n: u32| h * n as i32 / rows as i32;
                self.shape(SCROLL_X, y, 3, h, 1, LINE, 12, 1, 0);
                self.shape(SCROLL_X, y + part(first), 3, part(shown), 1, BLUE, 16, 1, 0);
            }
            return;
        }
        if above {
            self.shape(N / 2 - 10, 2, 20, 4, 2, BLUE, 10, 1, 0);
        }
        if below {
            self.shape(N / 2 - 10, BAR_Y - 6, 20, 4, 2, BLUE, 10, 1, 0);
        }
    }

    /// A panel instead of the tiles, for a card that can't be read or has no apps.
    pub fn message(&mut self, title: &[u8], mut s: &[u8]) {
        let (x, y, w, h) = (20, 40, N - 40, 120);
        self.shadow(x, y + 3, w, h, 14, 4);
        self.shape(x, y, w, h, 14, PAPER, 15, 1, 0);
        self.shape(x, y, w, h, 14, LINE, 16, 1, 1);
        self.text(x + (w - text_w(&FONT_B, title, 8)) / 2, y + 16, &FONT_B, title, INK, 8);
        // the text by words, on up to four lines
        let mut ly = y + 44;
        while !s.is_empty() && ly < y + h - 16 {
            let (piece, rest) = s.split_at(first_line(&FONT_XS, s, w - 28));
            self.text(x + (w - text_w(&FONT_XS, piece, 8)) / 2, ly, &FONT_XS, piece, DIM, 8);
            s = rest.trim_ascii_start();
            ly += 17;
        }
    }

    /// The bar with nothing on it.
    fn bare_bar(&mut self) {
        self.layer.alpha[(BAR_Y * N) as usize..].fill(0);
        let (top, below, end) = ((BAR_Y * N) as usize, ((BAR_Y + 1) * N) as usize, PIXELS);
        self.over_row(top, below, LINE, 16);
        self.over_row(below, end, 0xffff, bar_alpha());
    }

    /// Icons' bar: what the marked app is, or a note in its colour, and the keys under it.
    pub fn about_bar(&mut self, about: &[u8], colour: Option<u16>, keys: &[u8]) {
        self.bare_bar();
        for (line, y, c) in [(about, BAR_Y + 5, colour.unwrap_or(INK)), (keys, BAR_Y + 21, FAINT)] {
            let s = fit(&FONT_XS, line, LINE_W);
            // What will slide starts where it slides from.
            let x = if line.len() > s.get().len() || s.get().ends_with(b"...") { LINE_X } else { (N - text_w(&FONT_XS, s.get(), 8)) / 2 };
            self.text(x, y, &FONT_XS, s.get(), c, 8);
        }
    }

    /// The bar at the bottom: where the selection is (such as 3 / 7), and the keys, or a note in its colour instead.
    pub fn bar(&mut self, at: &[u8], keys: &[u8], note: &[u8], note_colour: u16) {
        self.bare_bar();
        let mark = self.text(12, BAR_Y + 7, &FONT_B, b"m-apps", WORDMARK, 12);
        if !at.is_empty() {
            self.text(N - 12 - text_w(&FONT_XS, at, 8), BAR_Y + 5, &FONT_XS, at, DIM, 8);
        }
        let last = if note.is_empty() { keys } else { note };
        if !last.is_empty() {
            let s = fit(&FONT_XS, last, N - 12 - mark - 10);
            let colour = if note.is_empty() { FAINT } else { note_colour };
            self.text(N - 12 - text_w(&FONT_XS, s.get(), 8), BAR_Y + 21, &FONT_XS, s.get(), colour, 8);
        }
    }

    /// The pixels of x0..x1 by y0..y1 (exclusive), RGB565 big-endian, x1-x0 to a row.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    pub fn render(&self, x0: i32, y0: i32, x1: i32, y1: i32, out: &mut [[u8; 2]]) {
        if x1 <= x0 {
            return;
        }
        for (y, out) in (y0..y1).zip(out.chunks_exact_mut((x1 - x0) as usize)) {
            // the bubbles on this row
            let mut on = [&self.bubbles[0]; BUBBLES];
            let mut n = 0;
            for b in self.bubbles.iter().filter(|_| !canvas::dark()) {
                let (cy, cx, r) = (b.y >> 4, b.x >> 4, b.r);
                if y >= cy - r && y < cy + r && cx + r > x0 && cx - r < x1 {
                    on[n] = b;
                    n += 1;
                }
            }
            let on = &on[..n];
            // the background repeats every four pixels
            let behind = [back(0, y), back(1, y), back(2, y), back(3, y)];
            let row = (y * N) as usize;
            let (a, c) = (row + x0 as usize, row + x1 as usize);
            let (a, c) = (&self.layer.alpha[a..c], &self.layer.colour[a..c]);
            for (((x, out), &ax), &cx) in (x0..x1).zip(out).zip(a).zip(c) {
                let p = if ax >= 16 {
                    cx
                } else {
                    let mut p = behind[(x & 3) as usize];
                    for b in on {
                        p = bubble_px(p, b, x, y);
                    }
                    if ax != 0 { mix(p, cx, u32::from(ax), 16) } else { p }
                };
                *out = p.to_be_bytes();
            }
        }
    }

    /// The bubbles a step on, which Dark has none of. `dirty` is called with each rectangle that needs drawing again, and
    /// the scene as it is then.
    pub fn step(&mut self, mut dirty: impl FnMut(&Scene<'_>, i32, i32, i32, i32)) {
        if canvas::dark() {
            return;
        }
        for i in 0..BUBBLES {
            let b = &mut self.bubbles[i];
            b.ox = b.x >> 4;
            b.oy = b.y >> 4;
            b.y -= b.speed;
            b.phase = b.phase.wrapping_add(1);
            b.x += sway(b.phase);
            let (ox, oy, r) = (b.ox, b.oy, b.r);
            if (b.y >> 4) + r < 0 {
                dirty(self, ox - r - 1, oy - r - 1, ox + r + 1, oy + r + 1);
                self.spawn(i, false);
                continue;
            }
            let (nx, ny, r) = (b.x >> 4, b.y >> 4, r + 1);
            dirty(self, nx.min(ox) - r, ny.min(oy) - r, nx.max(ox) + r, ny.max(oy) + r);
        }
    }
}
