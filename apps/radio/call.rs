// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! Gets through to a server: its address by DNS, the way there, and the connection.
use crate::bsp::fm1_ble::rng32;
use crate::dns;
use crate::http::Url;
use crate::net::Radio;

const DNS_PORT: u16 = 53;
pub const DNS_FROM: u16 = 49_153;
const ASK_MS: u32 = 1000;
const ASKS: u32 = 6;
const CONNECT_MS: u32 = 10_000;

/// One connection of a tcp.rs, whatever its size.
pub trait Line {
    fn open(&mut self, radio: &mut Radio, port: u16, ip: u32, to: u16, now: u32);
    fn up(&self) -> bool;
    fn down(&self) -> bool;
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Naming,
    Connecting,
    Up,
}

pub enum Called {
    /// Not yet.
    Waiting,
    Up,
    Failed(&'static str),
}

pub struct Call {
    step: Step,
    at: u32,
    asks: u32,
    question: u16,
    ip: Option<u32>,
    none: bool,
    port: u16,
}

impl Call {
    /// `port`: ours, of which each call takes the one two on, so that two callers never meet.
    pub fn new(port: u16) -> Call {
        Call { step: Step::Up, at: 0, asks: 0, question: 0, ip: None, none: false, port }
    }

    pub fn start(&mut self, now: u32, url: &Url) {
        (self.step, self.at, self.asks, self.none) = (Step::Naming, now, 0, false);
        self.question = rng32() as u16;
        self.ip = dns::literal(url.host);
        self.port = if self.port >= 60_000 { 49_200 + (self.port & 1) } else { self.port + 2 };
    }

    pub fn naming(&self) -> bool {
        self.step == Step::Naming
    }

    /// A datagram to DNS_FROM.
    pub fn heard(&mut self, from: u16, m: &[u8]) {
        if from != DNS_PORT || self.step != Step::Naming || self.ip.is_some() {
            return;
        }
        match dns::answer(self.question, m) {
            Some(Some(ip)) => self.ip = Some(ip),
            Some(None) => self.none = true,
            None => {}
        }
    }

    pub fn turn(&mut self, now: u32, radio: &mut Radio, url: &Url, line: &mut dyn Line) -> Called {
        match self.step {
            Step::Up => return Called::Up,
            Step::Connecting => {
                if line.up() {
                    self.step = Step::Up;
                    return Called::Up;
                }
                if line.down() || now.wrapping_sub(self.at) > CONNECT_MS {
                    return Called::Failed("No connection");
                }
                return Called::Waiting;
            }
            Step::Naming => {}
        }
        if self.none {
            return Called::Failed("No such station");
        }
        let due = now.wrapping_sub(self.at) >= self.asks * ASK_MS;
        if let Some(ip) = self.ip {
            // The way there first, asked for once a second.
            if due || self.asks == 0 {
                self.asks += 1;
                if radio.way(ip) {
                    line.open(radio, self.port, ip, url.port, now);
                    (self.step, self.at) = (Step::Connecting, now);
                } else if self.asks > ASKS {
                    return Called::Failed("No way out");
                } else {
                    // The answer is there in a few ms.
                    self.at = now.wrapping_sub(self.asks * ASK_MS - 20);
                }
            }
        } else if due {
            self.asks += 1;
            let mut b = [0u8; 300];
            let Some(n) = dns::ask(self.question, url.host, &mut b) else { return Called::Failed("Not an address") };
            if self.asks > ASKS {
                return Called::Failed("Its name wasn't found");
            }
            let dns = radio.dns();
            if radio.way(dns) {
                radio.segments().udp(DNS_FROM, dns, DNS_PORT, &b[..n]);
            } else {
                self.at = now.wrapping_sub(self.asks * ASK_MS - 20);
            }
        }
        Called::Waiting
    }
}
