// SPDX-License-Identifier: MIT
//! A destructive action requires release, then a fresh continuous physical hold.
#[derive(Clone, Copy, PartialEq)]
pub enum Decision {
    Waiting,
    Confirmed,
    Cancelled,
}
pub struct Hold {
    released: bool,
    since: Option<u32>,
    required: u32,
}
impl Hold {
    pub const fn new(required: u32) -> Self {
        Self {
            released: false,
            since: None,
            required,
        }
    }
    pub fn poll(&mut self, now: u32, held: bool, back: bool) -> Decision {
        if back {
            return Decision::Cancelled;
        }
        if !self.released {
            self.released = !held;
            return Decision::Waiting;
        }
        if !held {
            self.since = None;
            return Decision::Waiting;
        }
        let start = *self.since.get_or_insert(now);
        if now.wrapping_sub(start) >= self.required {
            Decision::Confirmed
        } else {
            Decision::Waiting
        }
    }
}
