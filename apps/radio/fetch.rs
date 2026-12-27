// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! A station's stream over an open connection: the request, the answer's head, then its sound, with http or https.
use crate::http::{self, Answer, Head, Request, Text, Titles, URL_MAX};
use crate::tls::{Breathe, Tls};

/// An open connection.
pub trait Pipe {
    /// What has come, up to to.len() bytes, taken: how many.
    fn read(&mut self, to: &mut [u8]) -> usize;
    /// How many bytes went.
    fn write(&mut self, from: &[u8]) -> usize;
    /// Nothing more will come.
    fn ended(&self) -> bool;
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    /// The TLS handshake.
    Securing,
    Asking,
    /// The head is coming.
    Waiting,
    Playing,
    /// `Fetch::url` is where to go now.
    Elsewhere,
    Failed(&'static str),
}

pub struct Fetch {
    pub url: Text<URL_MAX>,
    next: Text<URL_MAX>,
    request: Request,
    pub head: Head,
    pub titles: Titles,
    sent: usize,
    secure: bool,
    pub phase: Phase,
    pub tls_error: i32,
}

impl Fetch {
    pub const fn new() -> Fetch {
        Fetch {
            url: Text::new(), next: Text::new(), request: Text::new(), head: Head::new(), titles: Titles::new(),
            sent: 0, secure: false, phase: Phase::Asking, tls_error: 0,
        }
    }

    /// Starts asking for `url`, just connected to.
    pub fn start(&mut self, tls: &mut Tls, entropy: &[u8; 32]) {
        self.head.clear();
        self.titles.start(0);
        (self.sent, self.tls_error) = (0, 0);
        let Some(u) = http::split(self.url.bytes()) else {
            self.phase = Phase::Failed("Not a web address");
            return;
        };
        self.secure = u.secure;
        self.phase = if !http::request(&u, &mut self.request) {
            Phase::Failed("Address too long")
        } else if !u.secure {
            Phase::Asking
        } else if tls.start(u.host, entropy) {
            Phase::Securing
        } else {
            Phase::Failed("HTTPS didn't start")
        };
    }

    fn take(&mut self, pipe: &mut dyn Pipe, tls: &mut Tls, to: &mut [u8], breathe: Breathe) -> usize {
        if !self.secure {
            return pipe.read(to);
        }
        let mut n = 0;
        while n < to.len() {
            tls.turn(pipe, breathe);
            let got = tls.read(&mut to[n..]);
            if got == 0 {
                break;
            }
            n += got;
        }
        n
    }

    /// Whether nothing more will come: ask only after a read() that gave nothing.
    pub fn ended(&mut self, pipe: &dyn Pipe, tls: &Tls) -> bool {
        if self.secure
            && let Some(e) = tls.closed()
        {
            self.tls_error = e;
            return true;
        }
        pipe.ended()
    }

    /// Goes on, up to the sound.
    pub fn turn(&mut self, pipe: &mut dyn Pipe, tls: &mut Tls) {
        if self.phase == Phase::Securing {
            tls.turn(pipe, &mut || {});
            if tls.ready() {
                self.phase = Phase::Asking;
            } else if self.ended(pipe, tls) {
                self.phase = Phase::Failed("HTTPS failed");
            }
        }
        if self.phase == Phase::Asking {
            let left = &self.request.bytes()[self.sent..];
            self.sent += if self.secure { tls.write(left) } else { pipe.write(left) };
            if self.secure {
                tls.turn(pipe, &mut || {});
            }
            if self.sent == self.request.bytes().len() {
                self.phase = Phase::Waiting;
            } else if self.ended(pipe, tls) {
                self.phase = Phase::Failed("The server hung up");
            }
        }
        while self.phase == Phase::Waiting {
            let mut c = [0u8];
            if self.take(pipe, tls, &mut c, &mut || {}) == 0 {
                if self.ended(pipe, tls) {
                    self.phase = Phase::Failed("The server hung up");
                }
                return;
            }
            self.phase = match self.head.feed(c[0]) {
                Answer::More => continue,
                Answer::Sound => {
                    self.titles.start(self.head.every);
                    Phase::Playing
                }
                Answer::Failed(why) => Phase::Failed(why),
                Answer::Elsewhere => {
                    let to = http::split(self.url.bytes())
                        .is_some_and(|u| http::redirect(&u, self.head.location(), &mut self.next));
                    if to {
                        self.url.set(self.next.bytes());
                        Phase::Elsewhere
                    } else {
                        Phase::Failed("Address too long")
                    }
                }
            };
        }
    }

    /// The sound that has come, without the titles; breathe is called now and then while it's got.
    pub fn sound(&mut self, pipe: &mut dyn Pipe, tls: &mut Tls, to: &mut [u8], breathe: Breathe) -> usize {
        // All of it may be a title: then there may be sound after it.
        loop {
            let n = self.take(pipe, tls, to, breathe);
            let s = self.titles.sound(&mut to[..n]);
            if s != 0 || n == 0 {
                return s;
            }
        }
    }
}
