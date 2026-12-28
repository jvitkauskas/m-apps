// SPDX-License-Identifier: MIT
//! libFuzzer: apps/share/tcp.rs on any segments, as the radio hands them on, with the app's side (reading, writing,
//! closing) and the timers between them. The input is steps: a byte saying what, then for a segment its length (a
//! byte) and its bytes, to which the harness gives a right checksum (else nearly all of them stop there), from one of
//! two peers. Nothing may panic (a bounds check, an overflow: this is built with overflow checks), and every segment the
//! server sends must fit the room it was given and carry a header that fits it.
#![no_main]
#[macro_use]
#[path = "target.rs"]
mod target;
#[allow(dead_code)]
#[path = "../../apps/share/tcp.rs"]
mod tcp;
use tcp::{CONNS, RXB, TXB, Tcp, Wire};

const US: u32 = 0xC0A8_0105;
const PEERS: [u32; 2] = [0xC0A8_0109, 0xC0A8_010A];

struct Out {
    buf: [u8; 600],
    room: usize,
}

impl Wire for Out {
    fn segment(&mut self, _dst: u32) -> Option<&mut [u8]> {
        if self.room == 0 { None } else { Some(&mut self.buf[..self.room]) }
    }
    fn send(&mut self, dst: u32, len: usize) {
        assert!(len <= self.room && len >= 20 && PEERS.contains(&dst));
        let hl = usize::from(self.buf[12] >> 4) * 4;
        assert!((20..=len).contains(&hl));
    }
}

fn checksum(src: u32, seg: &mut [u8]) {
    if seg.len() < 18 {
        return;
    }
    seg[16] = 0;
    seg[17] = 0;
    let mut s = (src >> 16) + (src & 0xFFFF) + (US >> 16) + (US & 0xFFFF) + 6 + seg.len() as u32;
    for p in seg.chunks(2) {
        s += u32::from(p[0]) << 8 | u32::from(*p.get(1).unwrap_or(&0));
    }
    while s >> 16 != 0 {
        s = (s & 0xFFFF) + (s >> 16);
    }
    let c = !(s as u16);
    seg[16..18].copy_from_slice(&c.to_be_bytes());
}

fuzz!(|data| {
    let mut t: Box<Tcp> = Box::new(Tcp::new());
    t.ip = US;
    t.listen(445, 536, 536);
    let mut w = Out { buf: [0; 600], room: 600 };
    let mut ms = 0u32;
    let mut d = data;
    let mut seg = [0u8; 600];
    let mut buf = [0u8; 2048];
    while let [op, rest @ ..] = d {
        d = rest;
        let op = *op;
        match op & 7 {
            // a segment from a peer
            0 | 1 | 2 => {
                let [len, rest @ ..] = d else { break };
                let n = usize::from(*len).min(rest.len()) + 20 * usize::from(op & 8 != 0);
                let n = n.min(rest.len());
                seg[..n].copy_from_slice(&rest[..n]);
                d = &rest[n..];
                let src = PEERS[usize::from(op >> 7)];
                // most of them to the port listened on
                if op & 0x40 == 0 && n >= 4 {
                    seg[2..4].copy_from_slice(&445u16.to_be_bytes());
                }
                if op & 0x20 == 0 {
                    checksum(src, &mut seg[..n]);
                }
                t.rx(&mut w, ms, src, US, &seg[..n]);
            }
            // time passes: a little, or a lot
            3 => {
                let [k, rest @ ..] = d else { break };
                d = rest;
                ms = ms.wrapping_add(if op & 8 != 0 { u32::from(*k) * 4000 } else { u32::from(*k) * 4 });
                t.poll(&mut w, ms);
            }
            // the app reads
            4 => {
                let i = usize::from(op >> 4) % CONNS;
                let n = t.avail(i);
                assert!(n <= RXB);
                let got = t.peek(i, usize::from(op >> 6), &mut buf);
                assert!(got <= buf.len() && got <= n);
                t.take(i, got.max(usize::from(op >> 3)));
            }
            // the app writes
            5 => {
                let i = usize::from(op >> 4) % CONNS;
                let room = t.space(i);
                assert!(room <= TXB);
                let n = t.write(i, &buf[..usize::from(op) * 8]);
                assert!(n <= room);
            }
            // the app closes or aborts; the way out shut or narrow for a while
            6 => {
                let i = usize::from(op >> 4) % CONNS;
                if op & 8 != 0 { t.close(&mut w, i) } else { t.abort(&mut w, i) }
            }
            _ => {
                w.room = [600, 0, 40, 20, 100, 576, 32, 600][usize::from(op >> 5)];
            }
        }
    }
    t.reset_all(&mut w);
    t.forget_all();
});
