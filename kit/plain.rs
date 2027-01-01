// SPDX-License-Identifier: MIT
//! Text from outside in the font's characters, which are ASCII: accents dropped, and curly quotes and dashes straight.

/// The nearest the font has: it's ASCII.
pub fn plain(c: char) -> u8 {
    const LATIN: &[u8; 64] = b"AAAAAAACEEEEIIIIDNOOOOOxOUUUUYTsaaaaaaaceeeeiiiidnooooo/ouuuuyty";
    match c {
        ' '..='~' => c as u8,
        '\u{a0}' | '\u{2000}'..='\u{200a}' => b' ',
        '\u{c0}'..='\u{ff}' => LATIN[c as usize - 0xc0],
        '\u{2010}'..='\u{2015}' | '\u{2212}' => b'-',
        '\u{2018}' | '\u{2019}' | '\u{b4}' => b'\'',
        '\u{201c}' | '\u{201d}' | '\u{ab}' | '\u{bb}' => b'"',
        '\u{2022}' | '\u{b7}' => b'*',
        '\u{2026}' => b'.',
        _ => b'?',
    }
}

/// The character at the start of these bytes, which may not be UTF-8, and its length.
pub fn first(s: &[u8]) -> (char, usize) {
    let n = match s[0] {
        0..0x80 => return (s[0] as char, 1),
        0xc0..0xe0 => 2,
        0xe0..0xf0 => 3,
        0xf0.. => 4,
        _ => 1,
    };
    let c = s.get(..n).and_then(|b| core::str::from_utf8(b).ok()).and_then(|t| t.chars().next());
    c.map_or(('\u{fffd}', 1), |c| (c, n))
}

/// A name, such as a network's, as it's shown: UTF-8, or Latin-1 where it isn't. Cut at `room`.
pub fn name<'a>(raw: &[u8], room: &'a mut [u8; 64]) -> &'a [u8] {
    let (mut i, mut n) = (0, 0);
    while i < raw.len() && n < room.len() {
        let (c, took) = first(&raw[i..]);
        room[n] = plain(if c == '\u{fffd}' && took == 1 { char::from(raw[i]) } else { c });
        i += took;
        n += 1;
    }
    &room[..n]
}
