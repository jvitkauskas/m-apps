// SPDX-License-Identifier: MIT
//! apps/share/mdns.rs on a computer: the questions macOS asks (fm-1.local's address, the SMB service, the share's SRV
//! and TXT, the service types), read back with a small DNS reader written here; legacy resolvers; what isn't ours or
//! isn't a question; names cut short or pointing in loops.
#[allow(dead_code)]
#[path = "../apps/share/mdns.rs"]
mod mdns;

use std::sync::atomic::{AtomicBool, Ordering};

static FAILED: AtomicBool = AtomicBool::new(false);

macro_rules! check {
    ($x:expr) => {
        if !($x) {
            println!("{}:{}: {}", file!(), line!(), stringify!($x));
            FAILED.store(true, Ordering::Relaxed);
        }
    };
}

const IP: u32 = 0xC0A8_02A3;

fn query(id: u16, flags: u16, questions: &[(&str, u16)]) -> Vec<u8> {
    let mut q = id.to_be_bytes().to_vec();
    q.extend_from_slice(&flags.to_be_bytes());
    q.extend_from_slice(&(questions.len() as u16).to_be_bytes());
    q.extend_from_slice(&[0; 6]);
    for (name, kind) in questions {
        q.extend_from_slice(&labels(name));
        q.extend_from_slice(&kind.to_be_bytes());
        q.extend_from_slice(&[0x80, 1]); // QU bit, class IN
    }
    q
}

fn labels(name: &str) -> Vec<u8> {
    let mut b = Vec::new();
    for l in name.split('.') {
        b.push(l.len() as u8);
        b.extend_from_slice(l.as_bytes());
    }
    b.push(0);
    b
}

/// A record read back: its name, type, class, TTL and data (a name for PTR, port and target for SRV).
#[derive(Debug, PartialEq)]
struct Rr {
    name: String,
    kind: u16,
    class: u16,
    ttl: u32,
    data: String,
}

fn name(m: &[u8], mut o: usize) -> (String, usize) {
    let (mut parts, mut end, mut jumps) = (Vec::new(), None, 0);
    loop {
        let l = usize::from(m[o]);
        if l == 0 {
            return (parts.join("."), end.unwrap_or(o + 1));
        }
        if l & 0xC0 == 0xC0 {
            end.get_or_insert(o + 2);
            o = (l & 0x3F) << 8 | usize::from(m[o + 1]);
            jumps += 1;
            assert!(jumps < 20);
            continue;
        }
        parts.push(String::from_utf8_lossy(&m[o + 1..o + 1 + l]).into_owned());
        o += 1 + l;
    }
}

/// The header's id, flags and counts, and every record.
fn parse(m: &[u8]) -> (u16, u16, [u16; 4], Vec<Rr>) {
    let r16 = |o: usize| u16::from_be_bytes([m[o], m[o + 1]]);
    let counts = [r16(4), r16(6), r16(8), r16(10)];
    let mut o = 12;
    for _ in 0..counts[0] {
        o = name(m, o).1 + 4;
    }
    let mut rrs = Vec::new();
    for _ in 0..counts[1] + counts[2] + counts[3] {
        let (n, at) = name(m, o);
        let (kind, class) = (r16(at), r16(at + 2));
        let ttl = u32::from_be_bytes([m[at + 4], m[at + 5], m[at + 6], m[at + 7]]);
        let len = usize::from(r16(at + 8));
        let d = at + 10;
        let data = match kind {
            1 => format!("{}.{}.{}.{}", m[d], m[d + 1], m[d + 2], m[d + 3]),
            12 => name(m, d).0,
            33 => format!("{} {}", r16(d + 4), name(m, d + 6).0),
            _ => format!("{:?}", &m[d..d + len]),
        };
        rrs.push(Rr { name: n, kind, class, ttl, data });
        o = d + len;
    }
    check!(o == m.len());
    (r16(0), r16(2), counts, rrs)
}

fn ask(q: &[u8], port: u16) -> Option<(u16, u16, [u16; 4], Vec<Rr>)> {
    let mut out = [0u8; 1500];
    let n = mdns::answer(q, IP, port, &mut out);
    if n == 0 { None } else { Some(parse(&out[..n])) }
}

fn kinds(rrs: &[Rr]) -> Vec<u16> {
    rrs.iter().map(|r| r.kind).collect()
}

fn main() {
    // fm-1.local's address, asked by name in any case: one answer, unique (cache-flush), to the group (id 0).
    for n in ["fm-1.local", "FM-1.LOCAL"] {
        let a = ask(&query(7, 0, &[(n, 1)]), 5353);
        check!(a.as_ref().is_some_and(|(id, flags, c, rrs)| *id == 0 && *flags == 0x8400 && *c == [0, 1, 0, 0]
            && rrs[0] == Rr { name: "fm-1.local".into(), kind: 1, class: 0x8001, ttl: 120, data: "192.168.2.163".into() }));
    }
    // The SMB service: its PTR to the share, and the share's SRV, TXT and address as additional records.
    let a = ask(&query(0, 0, &[("_smb._tcp.local", 12)]), 5353);
    check!(a.as_ref().is_some_and(|(_, _, c, rrs)| *c == [0, 1, 0, 3] && kinds(rrs) == [12, 33, 16, 1]
        && rrs[0].data == "FM-1._smb._tcp.local" && rrs[0].class == 1 && rrs[0].ttl == 4500
        && rrs[1].name == "FM-1._smb._tcp.local" && rrs[1].data == "445 fm-1.local" && rrs[1].class == 0x8001
        && rrs[3].data == "192.168.2.163"));
    // The share's SRV and TXT (two questions, the second's name compressed to the first), the address added.
    let mut q = query(0, 0, &[("FM-1._smb._tcp.local", 33)]);
    q[5] = 2;
    q.extend_from_slice(&[0xC0, 12, 0, 16, 0, 1]);
    let a = ask(&q, 5353);
    check!(a.as_ref().is_some_and(|(_, _, c, rrs)| *c == [0, 2, 0, 1] && kinds(rrs) == [33, 16, 1]));
    // ANY for the share: SRV and TXT.
    let a = ask(&query(0, 0, &[("fm-1._smb._tcp.local", 255)]), 5353);
    check!(a.as_ref().is_some_and(|(_, _, c, rrs)| *c == [0, 2, 0, 1] && kinds(rrs) == [33, 16, 1]));
    // The service types: _smb._tcp.
    let a = ask(&query(0, 0, &[("_services._dns-sd._udp.local", 12)]), 5353);
    check!(a.as_ref().is_some_and(|(_, _, c, rrs)| *c == [0, 1, 0, 0] && rrs[0].data == "_smb._tcp.local"));
    // A legacy resolver (not port 5353): its id back, no cache-flush bits.
    let a = ask(&query(0xBEEF, 0x0100, &[("fm-1.local", 1)]), 53000);
    check!(a.as_ref().is_some_and(|(id, _, _, rrs)| *id == 0xBEEF && rrs[0].class == 1));
    // Not ours, not the type, an answer rather than a question, an opcode other than a query: nothing.
    check!(ask(&query(0, 0, &[("other.local", 1)]), 5353).is_none());
    check!(ask(&query(0, 0, &[("fm-1.local", 28)]), 5353).is_none());
    check!(ask(&query(0, 0, &[("fm-1.local.x", 1)]), 5353).is_none());
    check!(ask(&query(0, 0, &[("fm-1", 1)]), 5353).is_none());
    check!(ask(&query(0, 0x8400, &[("fm-1.local", 1)]), 5353).is_none());
    check!(ask(&query(0, 0x2800, &[("fm-1.local", 1)]), 5353).is_none());
    // A name pointing at itself, past the end, or cut short anywhere: no panic, and no answer from a cut name.
    let mut q = query(0, 0, &[]);
    q[5] = 1;
    q.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1]);
    check!(ask(&q, 5353).is_none());
    q[13] = 200;
    check!(ask(&q, 5353).is_none());
    let full = query(0, 0, &[("_smb._tcp.local", 12)]);
    for n in 0..full.len() - 4 {
        check!(ask(&full[..n], 5353).is_none());
    }
    // A name longer than a name may be: refused, not overrun.
    let long = ["a"; 130].join(".");
    check!(ask(&query(0, 0, &[(long.as_str(), 1)]), 5353).is_none());
    // Too little room for the answer: nothing, rather than half of one.
    let mut small = [0u8; 60];
    check!(mdns::answer(&full, IP, 5353, &mut small) == 0);
    // The announcement: every record, as answers.
    let mut out = [0u8; 1500];
    let n = mdns::announce(IP, &mut out);
    let (id, _, c, rrs) = parse(&out[..n]);
    check!(id == 0 && c == [0, 5, 0, 0] && kinds(&rrs) == [12, 12, 33, 16, 1]);
    if FAILED.load(Ordering::Relaxed) {
        std::process::exit(1);
    }
    println!("share mdns OK");
}
