// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! SMB over the TCP connections: each connection's messages (a 4-byte length, then the message) read whole once all of
//! them is in, answered by its own smb::Server into its own reply, which goes into the connection's send ring as room
//! comes. One request at a time on a connection: the next waits until the reply is all in the ring.

use crate::smb::{Fs, MAX_IO, Server};
use crate::tcp::{CONNS, Tcp, Wire};

/// The largest message: a READ's or WRITE's data and its headers.
pub const MSG_MAX: usize = MAX_IO as usize + 1024;

struct Session {
    num: u32,
    server: Server,
    out: [u8; MSG_MAX + 4],
    out_len: usize,
    out_off: usize,
}

pub struct Serve {
    s: [Session; CONNS],
    req: [u8; MSG_MAX],
    /// Requests answered, and connections dropped for a message that couldn't be one.
    pub answered: u32,
    pub refused: u32,
}

impl Serve {
    /// All zeros: a static of it takes no room in the app's file.
    pub const fn new() -> Serve {
        Serve {
            s: [const { Session { num: 0, server: Server::new(), out: [0; MSG_MAX + 4], out_len: 0, out_off: 0 } };
                CONNS],
            req: [0; MSG_MAX],
            answered: 0,
            refused: 0,
        }
    }

    /// Once a main-loop pass, after tcp has taken what came in. now: the time as a FILETIME.
    pub fn poll<F: Fs>(&mut self, tcp: &mut Tcp, w: &mut dyn Wire, fs: &mut F, now: u64) {
        for i in 0..CONNS {
            let num = tcp.conn(i);
            let ss = &mut self.s[i];
            if num == 0 {
                if ss.num != 0 {
                    ss.num = 0;
                    fs.flush(); // (what the client wrote, safe on the card)
                }
                continue;
            }
            if num != ss.num {
                ss.num = num;
                ss.server.reset();
                ss.out_len = 0;
                ss.out_off = 0;
            }
            loop {
                let ss = &mut self.s[i];
                if ss.out_off < ss.out_len {
                    ss.out_off += tcp.write(i, &ss.out[ss.out_off..ss.out_len]);
                    if ss.out_off < ss.out_len {
                        break; // (the rest when the ring has room)
                    }
                }
                let mut h = [0u8; 4];
                if tcp.peek(i, 0, &mut h) < 4 {
                    if tcp.eof(i) {
                        tcp.close(w, i);
                    }
                    break;
                }
                let len = (usize::from(h[1]) << 16) | (usize::from(h[2]) << 8) | usize::from(h[3]);
                if h[0] != 0 || len > MSG_MAX {
                    self.refused += 1;
                    tcp.abort(w, i);
                    break;
                }
                if tcp.avail(i) < 4 + len {
                    break; // (the rest of it on its way)
                }
                tcp.peek(i, 4, &mut self.req[..len]);
                tcp.take(i, 4 + len);
                let ss = &mut self.s[i];
                ss.server.now = now;
                let n = ss.server.message(fs, &self.req[..len], &mut ss.out[4..]);
                self.answered += 1;
                if n == 0 {
                    continue; // (a CANCEL: no answer)
                }
                ss.out[..4].copy_from_slice(&[0, (n >> 16) as u8, (n >> 8) as u8, n as u8]);
                (ss.out_len, ss.out_off) = (4 + n, 0);
            }
        }
    }
}
