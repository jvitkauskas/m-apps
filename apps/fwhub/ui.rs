// SPDX-License-Identifier: MIT
//! Explicit text, headings and actions; streamed scanlines, never a full framebuffer.
#[allow(dead_code)]
#[path = "../../kit/pixel_font.rs"]
mod glyphs;
pub const fn rgb(r: u16, g: u16, b: u16) -> u16 {
    ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)
}
pub const BG: u16 = rgb(21, 18, 19);
pub const PANEL: u16 = rgb(34, 30, 31);
pub const BORDER: u16 = rgb(58, 52, 53);
pub const TEXT: u16 = rgb(239, 232, 225);
pub const CYAN: u16 = rgb(66, 245, 245);
pub const DIM: u16 = rgb(163, 154, 148);
pub const PINK: u16 = rgb(244, 192, 203);
pub const MINT: u16 = rgb(95, 227, 161);
const PLAIN: u8 = 0;
const BUTTON: u8 = 1;
const TITLE: u8 = 2;
const MENU: u8 = 1;
const CARDS: u8 = 2;
const SEARCH: u8 = 3;
#[derive(Clone, Copy, PartialEq)]
struct Row {
    bytes: [u8; 40],
    len: u8,
    style: u8,
    color: u16,
}
impl Row {
    const ZERO: Self = Self {
        bytes: [0; 40],
        len: 0,
        style: PLAIN,
        color: 0,
    };
    fn text(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}
pub struct Screen {
    rows: [Row; 15],
    old: [Row; 15],
    fresh: bool,
    mode: u8,
    old_mode: u8,
}
impl Screen {
    pub const fn new() -> Self {
        Self {
            rows: [Row::ZERO; 15],
            old: [Row::ZERO; 15],
            fresh: false,
            mode: 0,
            old_mode: 0,
        }
    }
    pub fn clear(&mut self, title: &[u8]) {
        self.mode = 0;
        self.rows.fill(Row::ZERO);
        self.set(0, CYAN, title);
    }
    pub fn invalidate_progress(&mut self) {
        self.old[13].len = 255;
    }
    pub fn menu(&mut self) {
        self.mode = MENU;
    }
    pub fn cards(&mut self) {
        self.mode = CARDS;
    }
    pub fn searching(&self) -> bool {
        self.mode == SEARCH
    }
    pub fn keyboard(&mut self, labels: &[u8; 27], held: u32) {
        self.mode = SEARCH;
        self.set(8, TEXT, labels);
        self.set(9, 0, &held.to_le_bytes());
    }
    pub fn set(&mut self, row: usize, color: u16, text: &[u8]) {
        if row >= 15 {
            return;
        }
        let mut r = Row::ZERO;
        let n = text.len().min(40);
        r.bytes[..n].copy_from_slice(&text[..n]);
        r.len = n as u8;
        r.color = color;
        self.rows[row] = r;
    }
    pub fn button(&mut self, row: usize, color: u16, text: &[u8]) {
        self.set(row, color, text);
        if row < 15 {
            self.rows[row].style = BUTTON;
        }
    }
    pub fn heading(&mut self, row: usize, text: &[u8]) {
        self.set(row, TEXT, text);
        if row < 15 {
            self.rows[row].style = TITLE;
        }
    }
    /// Wrap prose at words and reserve a fixed number of rows.
    pub fn paragraph(
        &mut self,
        row: usize,
        color: u16,
        mut text: &[u8],
        width: usize,
        lines: usize,
        heading: bool,
    ) {
        for n in 0..lines {
            while text.first().is_some_and(|b| b.is_ascii_whitespace()) {
                text = &text[1..];
            }
            if text.is_empty() {
                break;
            }
            let limit = text.len().min(width);
            let cut = if limit < text.len() {
                text[..limit]
                    .iter()
                    .rposition(|b| b.is_ascii_whitespace())
                    .filter(|i| *i > 0)
                    .unwrap_or(limit)
            } else {
                limit
            };
            if heading {
                self.heading(row + n, &text[..cut]);
            } else {
                self.set(row + n, color, &text[..cut]);
            }
            text = &text[cut..];
            if n + 1 == lines && !text.is_empty() {
                let r = &mut self.rows[row + n];
                let len = r.len as usize;
                if len >= 3 {
                    r.bytes[len - 3..len].copy_from_slice(b"...");
                }
            }
        }
    }
    pub fn draw(&mut self, mut send: impl FnMut(u32, &[u8])) {
        for row in 0..15 {
            let (start, end) = if self.mode == MENU && (2..14).contains(&row) {
                let a = 2 + (row - 2) / 2 * 2;
                (a, a + 2)
            } else if self.mode == CARDS && (3..12).contains(&row) {
                let a = 3 + (row - 3) / 3 * 3;
                (a, a + 3)
            } else if self.mode == SEARCH && (8..13).contains(&row) {
                (8, 10)
            } else {
                (row, row + 1)
            };
            if self.fresh
                && self.mode == self.old_mode
                && self.rows[start..end] == self.old[start..end]
            {
                continue;
            }
            for yy in 0..16 {
                let y = row * 16 + yy;
                let mut bytes = [0u8; 480];
                for x in 0..240 {
                    bytes[x * 2..x * 2 + 2].copy_from_slice(&self.pixel(x, y).to_be_bytes());
                }
                send(y as u32, &bytes);
            }
        }
        self.old = self.rows;
        self.old_mode = self.mode;
        self.fresh = true;
    }
    fn pixel(&self, x: usize, y: usize) -> u16 {
        if self.mode == SEARCH && (128..208).contains(&y) {
            return self.piano(x, y - 128);
        }
        let row = y / 16;
        if self.mode == CARDS && (3..12).contains(&row) {
            let group = 3 + (row - 3) / 3 * 3;
            let gy = y - group * 16;
            let name = &self.rows[group];
            if name.len == 0 {
                return BG;
            }
            let selected = name.color == MINT;
            let mut c = panel(x, gy, 48, selected);
            if (13..34).contains(&x) && (9..37).contains(&gy) {
                let gx = x - 13;
                let wave = 14 + (gx * 7 + group * 3) % 17;
                if gy == wave || gx % 5 == 0 && (15..31).contains(&gy) {
                    c = if selected { CYAN } else { PINK };
                }
            }
            // Title's full 14 pixels can cross a scanline-strip boundary.
            for (offset, top, scale, color) in [(0, 6, 2, TEXT), (1, 24, 1, DIM), (2, 35, 1, MINT)]
            {
                if ink(self.rows[group + offset].text(), x, gy, 46, top, 222, scale) {
                    c = color;
                }
            }
            return c;
        }
        let menu = self.mode == MENU && (2..14).contains(&row);
        let owner = if menu { 2 + (row - 2) / 2 * 2 } else { row };
        let r = &self.rows[owner];
        let gy = if menu { y - owner * 16 } else { y % 16 };
        let button = menu || r.style == BUTTON;
        let selected = button && r.color == MINT;
        let mut c = if button && r.len > 0 {
            panel(x, gy, if menu { 32 } else { 16 }, selected)
        } else {
            BG
        };
        let (left, top, scale, right) = if r.style == TITLE {
            (12, 1, 2, 228)
        } else if button {
            (22, if menu { 12 } else { 4 }, 1, 222)
        } else if row == 0 {
            (36, 4, 1, 228)
        } else {
            (12, 4, 1, 228)
        };
        if row == 0 && r.style != TITLE && x < 28 {
            c = CYAN;
            if ink(b"MD", x, gy, 5, 4, 25, 1) {
                c = BG;
            }
        }
        if !menu && row == 1 && gy == 15 && r.style != TITLE {
            c = BORDER;
        }
        if selected && (12..15).contains(&x) && (if menu { 14..19 } else { 6..11 }).contains(&gy) {
            c = CYAN;
        }
        if ink(r.text(), x, gy, left, top, right, scale) {
            c = if button || r.style == TITLE {
                TEXT
            } else {
                r.color
            };
        }
        c
    }
    fn piano(&self, x: usize, y: usize) -> u16 {
        const BLACK: [bool; 12] = [
            false, true, false, true, false, true, false, false, true, false, true, false,
        ];
        let held = u32::from_le_bytes(self.rows[9].bytes[..4].try_into().unwrap_or([0; 4]));
        let mut c = BG;
        let mut wi = 0;
        for k in 0..27 {
            if BLACK[k % 12] {
                continue;
            }
            let left = 8 + wi * 14;
            wi += 1;
            if x >= left && x < left + 13 && y < 76 {
                let lit = held >> k & 1 != 0;
                c = if lit { CYAN } else { TEXT };
                if x == left || y == 75 {
                    c = BORDER;
                }
                let ch = self.rows[8].bytes[k];
                if ink(&[ch], x, y, left + 4, 58, left + 12, 1) {
                    c = BG;
                }
            }
        }
        wi = 0;
        for k in 0..27 {
            if !BLACK[k % 12] {
                wi += 1;
                continue;
            }
            let left = 8 + wi * 14 - 6;
            if x >= left && x < left + 12 && y < 43 {
                c = if held >> k & 1 != 0 { CYAN } else { BG };
                if x == left || x == left + 11 || y == 42 {
                    c = BORDER;
                }
                let ch = self.rows[8].bytes[k];
                if ink(&[ch], x, y, left + 3, 10, left + 11, 1) {
                    c = TEXT;
                }
            }
        }
        c
    }
}
fn panel(x: usize, y: usize, height: usize, selected: bool) -> u16 {
    let inset = if height == 16 { 1 } else { 3 };
    if !(8..232).contains(&x) || y < inset || y >= height - inset {
        return BG;
    }
    if x == 8 || x == 231 || y == inset || y == height - inset - 1 {
        if selected { CYAN } else { BORDER }
    } else if selected {
        rgb(28, 59, 61)
    } else {
        PANEL
    }
}
/// All text is bounded; oversized labels end in an ellipsis within the content area.
fn ink(
    text: &[u8],
    x: usize,
    y: usize,
    left: usize,
    top: usize,
    right: usize,
    scale: usize,
) -> bool {
    if x < left || x >= right || y < top || y >= top + 7 * scale {
        return false;
    }
    let capacity = (right - left) / (6 * scale);
    let i = (x - left) / (6 * scale);
    if i >= text.len() || i >= capacity {
        return false;
    }
    let ch = if text.len() > capacity && i >= capacity.saturating_sub(3) {
        b'.'
    } else {
        text[i].to_ascii_uppercase()
    };
    let gx = (x - left) % (6 * scale) / scale;
    let gy = (y - top) / scale;
    (32..=126).contains(&ch) && gx < 5 && glyphs::BIG[(ch - 32) as usize][gy] >> gx & 1 != 0
}
