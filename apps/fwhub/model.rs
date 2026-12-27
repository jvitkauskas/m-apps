// SPDX-License-Identifier: MIT
use crate::json::{Input, Json, Result};
pub fn text(b: &[u8]) -> &[u8] {
    &b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]
}
pub fn set(dst: &mut [u8], src: &[u8]) {
    dst.fill(0);
    let n = src.len().min(dst.len().saturating_sub(1));
    dst[..n].copy_from_slice(&src[..n]);
}
pub fn eq(a: &[u8], b: &[u8]) -> bool {
    text(a).eq_ignore_ascii_case(text(b))
}
pub fn contains(h: &[u8], n: &[u8]) -> bool {
    let h = text(h);
    let n = text(n);
    n.is_empty() || h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}
pub const RECORD: usize = 1536;
pub const MAX_ENTRIES: usize = 1024;
#[derive(Clone, Copy)]
pub struct Entry {
    pub id: [u8; 64],
    pub name: [u8; 80],
    pub author: [u8; 64],
    pub description: [u8; 384],
    pub version: [u8; 40],
    pub repo: [u8; 128],
    pub tag: [u8; 128],
    pub release: [u8; 256],
    pub asset: [u8; 48],
    pub kind: [u8; 16],
    pub identity: [u8; 40],
    pub sha: [u8; 32],
    pub size: u32,
    pub chip: u8,
    pub beta: bool,
    pub installs: u32,
}
impl Entry {
    pub const fn new() -> Self {
        Self {
            id: [0; 64],
            name: [0; 80],
            author: [0; 64],
            description: [0; 384],
            version: [0; 40],
            repo: [0; 128],
            tag: [0; 128],
            release: [0; 256],
            asset: [0; 48],
            kind: [0; 16],
            identity: [0; 40],
            sha: [0; 32],
            size: 0,
            chip: 0,
            beta: false,
            installs: 0,
        }
    }
    pub fn downloadable(&self) -> bool {
        self.size > 0
            && self.size <= 2 * 1024 * 1024
            && self.sha != [0; 32]
            && text(&self.identity).starts_with(b"FM-1_")
            && valid_repo(text(&self.repo))
            && (!text(&self.asset).is_empty() || !text(&self.tag).is_empty())
    }
    pub fn compatible(&self, jedec: u32) -> bool {
        !(jedec == 0xb36014 && self.chip == 1)
    }
    pub fn matches(&self, q: &[u8]) -> bool {
        contains(&self.name, q) || contains(&self.author, q) || contains(&self.description, q)
    }
    pub fn encode(&self) -> [u8; RECORD] {
        let mut b = [0; RECORD];
        let mut at = 0;
        for f in [
            &self.id[..],
            &self.name,
            &self.author,
            &self.description,
            &self.version,
            &self.repo,
            &self.tag,
            &self.release,
            &self.asset,
            &self.kind,
            &self.identity,
            &self.sha,
        ] {
            b[at..at + f.len()].copy_from_slice(f);
            at += f.len();
        }
        b[at..at + 4].copy_from_slice(&self.size.to_le_bytes());
        b[at + 4] = self.chip;
        b[at + 5] = self.beta as u8;
        b[1292..1296].copy_from_slice(&self.installs.to_le_bytes());
        let crc = crc32(&b[..RECORD - 4]);
        b[RECORD - 4..].copy_from_slice(&crc.to_le_bytes());
        b
    }
    pub fn decode(b: &[u8; RECORD]) -> Result<Self> {
        if crc32(&b[..RECORD - 4])
            != u32::from_le_bytes(b[RECORD - 4..].try_into().map_err(|_| "BAD RECORD")?)
        {
            return Err("DAMAGED RECORD");
        };
        let mut e = Self::new();
        let mut at = 0;
        for f in [
            &mut e.id[..],
            &mut e.name,
            &mut e.author,
            &mut e.description,
            &mut e.version,
            &mut e.repo,
            &mut e.tag,
            &mut e.release,
            &mut e.asset,
            &mut e.kind,
            &mut e.identity,
            &mut e.sha,
        ] {
            f.copy_from_slice(&b[at..at + f.len()]);
            at += f.len();
        }
        e.installs = u32::from_le_bytes(b[1292..1296].try_into().map_err(|_| "BAD RECORD")?);
        e.size = u32::from_le_bytes(b[at..at + 4].try_into().map_err(|_| "BAD RECORD")?);
        e.chip = b[at + 4];
        e.beta = b[at + 5] != 0;
        Ok(e)
    }
}
pub fn valid_repo(s: &[u8]) -> bool {
    let mut parts = s.split(|&b| b == b'/');
    let good = |p: &[u8]| {
        !p.is_empty()
            && p != b"."
            && p != b".."
            && p.iter()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b))
    };
    matches!((parts.next(),parts.next(),parts.next()),(Some(a),Some(b),None) if good(a)&&good(b))
}
pub fn unhex(s: &[u8], dst: &mut [u8]) -> Result<()> {
    if s.len() != dst.len() * 2 {
        return Err("INVALID HASH");
    };
    for (p, o) in s.chunks_exact(2).zip(dst) {
        let hex = |b| match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            b'A'..=b'F' => Ok(b - b'A' + 10),
            _ => Err("INVALID HASH"),
        };
        *o = hex(p[0])? * 16 + hex(p[1])?;
    }
    Ok(())
}
pub fn crc32(s: &[u8]) -> u32 {
    let mut c = u32::MAX;
    for &b in s {
        c ^= b as u32;
        for _ in 0..8 {
            c = c >> 1 ^ (0xedb88320u32.wrapping_mul(c & 1));
        }
    }
    !c
}
pub fn parse_entry<R: Input>(j: &mut Json<R>) -> Result<(Entry, bool)> {
    let mut e = Entry::new();
    let mut fm1 = true;
    j.expect(b'{')?;
    if j.take(b'}')? {
        return Err("EMPTY FIRMWARE");
    }
    loop {
        let mut key = [0; 64];
        j.string(&mut key)?;
        j.expect(b':')?;
        match text(&key) {
            b"id" => j.optional_string(&mut e.id)?,
            b"name" => {
                j.string(&mut e.name)?;
            }
            b"author" => {
                j.optional_string(&mut e.author)?;
            }
            b"what" => {
                j.string(&mut e.description)?;
            }
            b"version" => j.optional_string(&mut e.version)?,
            b"repo" => j.optional_string(&mut e.repo)?,
            b"tag" => j.optional_string(&mut e.tag)?,
            b"release" => j.optional_string(&mut e.release)?,
            b"asset" => j.optional_string(&mut e.asset)?,
            b"product" => j.optional_string(&mut e.identity)?,
            b"kind" => {
                if j.peek()? == Some(b'"') {
                    j.optional_string(&mut e.kind)?
                } else {
                    j.skip()?
                }
            }
            b"sha256" => {
                if j.peek()? == Some(b'n') {
                    j.skip()?
                } else {
                    let mut s = [0; 65];
                    j.optional_string(&mut s)?;
                    unhex(text(&s), &mut e.sha)?;
                }
            }
            b"installs" => {
                if j.peek()? == Some(b'n') {
                    j.skip()?
                } else {
                    e.installs = j.uint()?;
                }
            }
            b"size" => {
                if j.peek()? == Some(b'n') {
                    j.skip()?
                } else {
                    e.size = j.uint()?
                }
            }
            b"chip" => {
                let mut s = [0; 16];
                j.optional_string(&mut s)?;
                e.chip = if text(&s) == b"old" {
                    1
                } else if text(&s) == b"new" {
                    2
                } else {
                    0
                };
            }
            b"beta" => {
                if j.peek()? == Some(b't') {
                    j.literal(b"true")?;
                    e.beta = true;
                } else {
                    j.literal(b"false")?;
                }
            }
            b"devices" => {
                if j.peek()? == Some(b'n') {
                    j.skip()?;
                } else {
                    j.expect(b'[')?;
                    if !j.take(b']')? {
                        fm1 = false;
                        loop {
                            let mut s = [0; 64];
                            j.string(&mut s)?;
                            fm1 |= text(&s) == b"m-vave-fm-1";
                            if j.take(b']')? {
                                break;
                            }
                            j.expect(b',')?;
                        }
                    }
                }
            }
            _ => j.skip()?,
        }
        if j.take(b'}')? {
            break;
        }
        j.expect(b',')?;
    }
    if text(&e.id).is_empty()
        || !text(&e.id)
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b))
        || text(&e.name).is_empty()
    {
        return Err("INVALID FIRMWARE ID");
    };
    Ok((e, fm1))
}
