// SPDX-License-Identifier: MIT
//! libFuzzer: apps/share/mdns.rs on any datagram to 5353, as the radio hands it on: an answer must fit the room given,
//! whatever room that is (the first byte picks it), and be a message with a header. Names cut short, pointing past
//! the end or in loops: no panic (a bounds check, an overflow: this is built with overflow checks).
#![no_main]
#[macro_use]
#[path = "target.rs"]
mod target;
#[allow(dead_code)]
#[path = "../../apps/share/mdns.rs"]
mod mdns;

fuzz!(|data| {
    let [room, port, q @ ..] = data else { return };
    let mut out = [0u8; 1500];
    let room = (usize::from(*room) * 6).min(out.len());
    let port = if port & 1 != 0 { 5353 } else { 53000 };
    let n = mdns::answer(q, 0xC0A8_0105, port, &mut out[..room]);
    assert!(n <= room);
    if n != 0 {
        assert!(n >= 12 && out[2] & 0x80 != 0);
    }
});
