// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! The share's name on the network: an mDNS responder (RFC 6762) for fm-1.local, and DNS-SD (RFC 6763) for the share,
//! so Finder lists it under Network as "FM-1". Questions in, answers out; no probing, no known-answer suppression.

const LOCAL: &[u8] = b"local";
const HOST: &[&[u8]] = &[b"fm-1", LOCAL];
const SERVICE: &[&[u8]] = &[b"_smb", b"_tcp", LOCAL];
const INSTANCE: &[&[u8]] = &[b"FM-1", b"_smb", b"_tcp", LOCAL];
const SERVICES: &[&[u8]] = &[b"_services", b"_dns-sd", b"_udp", LOCAL];

const T_A: u16 = 1;
const T_PTR: u16 = 12;
const T_TXT: u16 = 16;
const T_SRV: u16 = 33;
const T_ANY: u16 = 255;

const A: u8 = 1;
const PTR: u8 = 2;
const SRV: u8 = 4;
const TXT: u8 = 8;
const ENUM: u8 = 16;

fn rd16(b: &[u8], o: usize) -> u16 {
    match b.get(o..o + 2) {
        Some(s) => u16::from_be_bytes([s[0], s[1]]),
        None => 0,
    }
}

/// The name at off in msg, its labels lowercased and joined by dots, into to (compression followed, bounded): its
/// length and where the question goes on.
fn read_name(msg: &[u8], mut off: usize, to: &mut [u8; 256]) -> Option<(usize, usize)> {
    let (mut n, mut next, mut jumps) = (0usize, 0usize, 0);
    loop {
        let len = usize::from(*msg.get(off)?);
        if len == 0 {
            if next == 0 {
                next = off + 1;
            }
            return Some((n, next));
        }
        if len & 0xC0 == 0xC0 {
            if next == 0 {
                next = off + 2;
            }
            jumps += 1;
            if jumps > 16 {
                return None;
            }
            off = (len & 0x3F) << 8 | usize::from(*msg.get(off + 1)?);
            continue;
        }
        let label = msg.get(off + 1..off + 1 + len)?;
        if n != 0 {
            *to.get_mut(n)? = b'.';
            n += 1;
        }
        for &c in label {
            *to.get_mut(n)? = c.to_ascii_lowercase();
            n += 1;
        }
        off += 1 + len;
    }
}

fn is(name: &[u8], labels: &[&[u8]]) -> bool {
    let mut at = 0;
    for (i, l) in labels.iter().enumerate() {
        if i != 0 {
            if name.get(at) != Some(&b'.') {
                return false;
            }
            at += 1;
        }
        let Some(part) = name.get(at..at + l.len()) else { return false };
        if !part.eq_ignore_ascii_case(l) {
            return false;
        }
        at += l.len();
    }
    at == name.len()
}

struct Out<'a> {
    b: &'a mut [u8],
    n: usize,
    ok: bool,
}

impl Out<'_> {
    fn bytes(&mut self, s: &[u8]) {
        match self.b.get_mut(self.n..self.n + s.len()) {
            Some(d) => {
                d.copy_from_slice(s);
                self.n += s.len();
            }
            None => self.ok = false,
        }
    }
    fn u16(&mut self, v: u16) {
        self.bytes(&v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_be_bytes());
    }
    fn name(&mut self, labels: &[&[u8]]) {
        for l in labels {
            self.bytes(&[l.len() as u8]);
            self.bytes(l);
        }
        self.bytes(&[0]);
    }
    /// A record: its name, type, class (with the cache-flush bit when it's ours alone), TTL, then its data.
    fn record(&mut self, name: &[&[u8]], kind: u16, unique: bool, ttl: u32, ip: u32) {
        self.name(name);
        self.u16(kind);
        self.u16(if unique { 0x8001 } else { 1 });
        self.u32(ttl);
        let len_at = self.n;
        self.u16(0);
        match kind {
            T_A => self.u32(ip),
            T_PTR if name == SERVICES => self.name(SERVICE),
            T_PTR => self.name(INSTANCE),
            T_SRV => {
                self.u16(0);
                self.u16(0);
                self.u16(445);
                self.name(HOST);
            }
            _ => self.bytes(&[0]), // TXT: one empty string
        }
        if !self.ok {
            return; // (out of room: the message is dropped)
        }
        let len = (self.n - len_at - 2) as u16;
        if let Some(d) = self.b.get_mut(len_at..len_at + 2) {
            d.copy_from_slice(&len.to_be_bytes());
        }
    }
}

/// The records in `want` (A, PTR, SRV, TXT, ENUM bits), those not asked for (`asked`) as additional records: the
/// message's length, 0 if it didn't fit. `id` is the query's (0 for multicast), `legacy` a resolver not on port 5353
/// (no cache-flush bits).
fn build(want: u8, asked: u8, ip: u32, id: u16, legacy: bool, out: &mut [u8]) -> usize {
    let mut o = Out { b: out, n: 0, ok: true };
    let count = |m: u8| (m & want).count_ones() as u16;
    o.u16(id);
    o.u16(0x8400);
    o.u16(0);
    o.u16(count(asked));
    o.u16(0);
    o.u16(count(!asked));
    let unique = !legacy;
    for pass in [true, false] {
        let take = |bit: u8| want & bit != 0 && (asked & bit != 0) == pass;
        if take(ENUM) {
            o.record(SERVICES, T_PTR, false, 4500, ip);
        }
        if take(PTR) {
            o.record(SERVICE, T_PTR, false, 4500, ip);
        }
        if take(SRV) {
            o.record(INSTANCE, T_SRV, unique, 120, ip);
        }
        if take(TXT) {
            o.record(INSTANCE, T_TXT, unique, 4500, ip);
        }
        if take(A) {
            o.record(HOST, T_A, unique, 120, ip);
        }
    }
    if o.ok { o.n } else { 0 }
}

/// A query in: the answer to send (0 for none: not a query, or nothing of ours asked). from_port is the asker's:
/// 5353 the answer goes to the group, else to the asker alone (a legacy resolver).
pub fn answer(q: &[u8], ip: u32, from_port: u16, out: &mut [u8]) -> usize {
    if q.len() < 12 || q[2] & 0x80 != 0 || q[2] & 0x78 != 0 {
        return 0;
    }
    let questions = rd16(q, 4);
    let mut asked = 0u8;
    let mut off = 12;
    let mut name = [0u8; 256];
    for _ in 0..questions.min(16) {
        let Some((n, next)) = read_name(q, off, &mut name) else { break };
        let (kind, nm) = (rd16(q, next), &name[..n]);
        off = next + 4;
        let any = kind == T_ANY;
        if is(nm, HOST) && (kind == T_A || any) {
            asked |= A;
        } else if is(nm, SERVICE) && (kind == T_PTR || any) {
            asked |= PTR;
        } else if is(nm, INSTANCE) {
            if kind == T_SRV || any {
                asked |= SRV;
            }
            if kind == T_TXT || any {
                asked |= TXT;
            }
        } else if is(nm, SERVICES) && (kind == T_PTR || any) {
            asked |= ENUM;
        }
    }
    if asked == 0 {
        return 0;
    }
    // What goes with an answer, so one exchange is enough: the share's SRV, TXT and the address with its PTR.
    let mut want = asked;
    if asked & PTR != 0 {
        want |= SRV | TXT | A;
    }
    if asked & SRV != 0 {
        want |= A;
    }
    let legacy = from_port != 5353;
    build(want, asked, ip, if legacy { rd16(q, 0) } else { 0 }, legacy, out)
}

/// Everything, unasked: what's sent after joining, so browsers see the share at once.
pub fn announce(ip: u32, out: &mut [u8]) -> usize {
    build(A | PTR | SRV | TXT | ENUM, A | PTR | SRV | TXT | ENUM, ip, 0, false, out)
}
