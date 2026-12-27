// SPDX-License-Identifier: MIT
//! A name's address: the question to a DNS server, and its answer read (RFC 1035).

/// The question for a name's IPv4 address, into b: its length, or None if the name can't be one.
pub fn ask(id: u16, name: &[u8], b: &mut [u8; 300]) -> Option<usize> {
    b[..12].copy_from_slice(&[(id >> 8) as u8, id as u8, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    let mut at = 12;
    if name.is_empty() || name.len() > 253 {
        return None;
    }
    for label in name.split(|&c| c == b'.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        b[at] = label.len() as u8;
        b[at + 1..at + 1 + label.len()].copy_from_slice(label);
        at += 1 + label.len();
    }
    // The root, type A, class IN.
    b[at..at + 5].copy_from_slice(&[0, 0, 1, 0, 1]);
    Some(at + 5)
}

/// The first address in an answer to question `id`: None if it isn't one, Some(None) if there's no such name.
pub fn answer(id: u16, m: &[u8]) -> Option<Option<u32>> {
    let word = |at: usize| Some(u16::from_be_bytes([*m.get(at)?, *m.get(at + 1)?]));
    if word(0)? != id || word(2)? & 0x8000 == 0 {
        return None;
    }
    // Past a name: labels, up to the root or a pointer.
    let past = |mut at: usize| loop {
        match *m.get(at)? {
            0 => return Some(at + 1),
            n if n & 0xc0 == 0xc0 => return Some(at + 2),
            n => at += 1 + usize::from(n),
        }
    };
    let mut at = 12;
    for _ in 0..word(4)? {
        at = past(at)? + 4;
    }
    for _ in 0..word(6)? {
        at = past(at)?;
        let (kind, class, n) = (word(at)?, word(at + 2)?, usize::from(word(at + 8)?));
        let data = m.get(at + 10..at + 10 + n)?;
        // (A CNAME is passed over: the server puts what it leads to after it.)
        if let (1, 1, &[a, b, c, d]) = (kind, class, data) {
            return Some(Some(u32::from_be_bytes([a, b, c, d])));
        }
        at += 10 + n;
    }
    Some(None)
}

/// An address written as one: "37.247.98.8".
pub fn literal(name: &[u8]) -> Option<u32> {
    let (mut ip, mut parts) = (0u32, 0);
    for p in name.split(|&c| c == b'.') {
        if p.is_empty() || p.len() > 3 || !p.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let v = p.iter().fold(0u32, |v, c| v * 10 + u32::from(c - b'0'));
        if v > 255 {
            return None;
        }
        ip = ip << 8 | v;
        parts += 1;
    }
    (parts == 4).then_some(ip)
}
