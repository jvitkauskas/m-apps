// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! HTTPS: BearSSL (c/tls.c) between a connection and what's read from it.
use crate::fetch::Pipe;
use crate::http::HOST_MAX;
use core::ffi::c_void;

unsafe extern "C" {
    fn radio_tls_start(host: *const u8, entropy: *const u8, buf: *mut u8, len: usize) -> i32;
    fn radio_tls_state() -> u32;
    fn radio_tls_error() -> i32;
    fn radio_tls_buf(which: u32, len: *mut usize) -> *mut u8;
    fn radio_tls_ack(which: u32, len: usize, breathe: extern "C" fn(*mut c_void), ctx: *mut c_void);
}

/// Called now and then while a record is opened, which can take longer than the sound can wait.
pub type Breathe<'a> = &'a mut dyn FnMut();

extern "C" fn breathe(ctx: *mut c_void) {
    // Safety: done()'s, which lends it for as long as the C runs.
    unsafe { (*ctx.cast::<Breathe<'_>>())() }
}

const CLOSED: u32 = 1;
const SEND_REC: u32 = 2;
const RECV_REC: u32 = 4;
const SEND_APP: u32 = 8;
const RECV_APP: u32 = 16;

/// BR_SSL_BUFSIZE_MONO: the largest record, 16 KiB, and what goes around it.
pub const BUFFER: usize = 16384 + 325;

/// The one TLS connection: BearSSL's state is c/tls.c's.
pub struct Tls {
    buffer: &'static mut [u8; BUFFER],
}

impl Tls {
    /// # Safety
    /// Called once: the C's state is this value's alone.
    pub unsafe fn claim(buffer: &'static mut [u8; BUFFER]) -> Tls {
        Tls { buffer }
    }

    pub fn start(&mut self, host: &[u8], entropy: &[u8; 32]) -> bool {
        let mut name = [0u8; HOST_MAX + 1];
        name[..host.len()].copy_from_slice(host);
        // Safety: the name ends in a zero, the entropy is 32 bytes, and the buffer is lent for as long as self is.
        unsafe { radio_tls_start(name.as_ptr(), entropy.as_ptr(), self.buffer.as_mut_ptr(), BUFFER) != 0 }
    }

    /// What `which` may hold now, or None. Safe to have one of at a time, as self is borrowed.
    fn part(&mut self, which: u32) -> Option<&mut [u8]> {
        let mut n = 0;
        // Safety: BearSSL gives n bytes of the buffer, its own until the ack.
        unsafe {
            if radio_tls_state() & which == 0 {
                return None;
            }
            let p = radio_tls_buf(which, &mut n);
            (!p.is_null() && n != 0).then(|| core::slice::from_raw_parts_mut(p, n))
        }
    }

    fn done(&mut self, which: u32, n: usize, mut b: Breathe) {
        // Safety: no more than part() gave; and the C calls b only before it returns.
        unsafe { radio_tls_ack(which, n, breathe, (&raw mut b).cast()) }
    }

    /// Records in and out, as far as they go.
    pub fn turn(&mut self, pipe: &mut dyn Pipe, breathe: Breathe) {
        loop {
            let mut moved = false;
            if let Some(b) = self.part(SEND_REC) {
                let n = pipe.write(b);
                if n != 0 {
                    self.done(SEND_REC, n, breathe);
                    moved = true;
                }
            }
            if let Some(b) = self.part(RECV_REC) {
                let n = pipe.read(b);
                if n != 0 {
                    self.done(RECV_REC, n, breathe);
                    moved = true;
                }
            }
            if !moved {
                return;
            }
        }
    }

    /// Whether the handshake is over, so what's asked can be written.
    pub fn ready(&mut self) -> bool {
        self.part(SEND_APP).is_some()
    }

    pub fn write(&mut self, from: &[u8]) -> usize {
        let Some(b) = self.part(SEND_APP) else { return 0 };
        let n = b.len().min(from.len());
        b[..n].copy_from_slice(&from[..n]);
        self.done(SEND_APP, n, &mut || {});
        n
    }

    pub fn read(&mut self, to: &mut [u8]) -> usize {
        let Some(b) = self.part(RECV_APP) else { return 0 };
        let n = b.len().min(to.len());
        to[..n].copy_from_slice(&b[..n]);
        self.done(RECV_APP, n, &mut || {});
        n
    }

    /// Whether it's over, and why (BearSSL's error, 0 for a proper end).
    pub fn closed(&self) -> Option<i32> {
        // Safety: only reads its state.
        unsafe { (radio_tls_state() & CLOSED != 0).then(|| radio_tls_error()) }
    }
}
