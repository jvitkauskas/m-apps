// SPDX-License-Identifier: MIT
//! Joining over a weak signal, on a computer: an access point's side of the WPA2 handshake against apps/wifi's
//! wifi_sta.rs, with messages lost and sent again, and the answers wifi_ip.rs's DHCP asks for.
#[allow(dead_code)]
#[path = "../apps/wifi/wifi_crypto.rs"]
mod wifi_crypto;
#[allow(dead_code)]
#[path = "../apps/wifi/wifi_ip.rs"]
mod wifi_ip;
#[allow(dead_code)]
#[path = "../apps/wifi/wifi_sta.rs"]
mod wifi_sta;

use std::sync::atomic::Ordering;
use wifi_ip::{Dhcp, WifiIp};
use wifi_sta::{Sta, State, derive_ptk};

const MAC: [u8; 6] = [2, 0x11, 0x22, 0x33, 0x44, 0x55];
const AP: [u8; 6] = [0x10, 0x20, 0x30, 0x40, 0x50, 0x60];
const PMK: [u8; 32] = [7; 32];
const ANONCE: [u8; 32] = [0xA5; 32];

fn some_bytes(out: &mut [u8]) {
    for (i, o) in out.iter_mut().enumerate() {
        *o = i as u8 * 3 + 1;
    }
}

fn keys_written() -> u32 {
    wifi_sta::mac::KEYS_WRITTEN.load(Ordering::Relaxed)
}

/// An EAPOL-Key frame from the access point, as the radio hears it; signed with the PTK's first 16 bytes if given.
fn key_message(info: u16, replay: u64, anonce: &[u8; 32], ptk: Option<&[u8; 48]>) -> Vec<u8> {
    let mut e = vec![0u8; 99];
    e[..4].copy_from_slice(&[2, 3, 0, 95]);
    e[4] = 2;
    e[5..7].copy_from_slice(&info.to_be_bytes());
    e[8] = 16;
    e[9..17].copy_from_slice(&replay.to_be_bytes());
    e[17..49].copy_from_slice(anonce);
    if let Some(ptk) = ptk {
        let mic = wifi_crypto::hmac_sha1(&ptk[..16], &e);
        e[81..97].copy_from_slice(&mic[..16]);
    }
    let mut f = vec![0x08, 0x02, 0, 0];
    f.extend_from_slice(&MAC);
    f.extend_from_slice(&AP);
    f.extend_from_slice(&AP);
    f.extend_from_slice(&[0, 0, 0xAA, 0xAA, 3, 0, 0, 0, 0x88, 0x8E]);
    f.extend(e);
    f
}

const M1: u16 = 0x008A;
const M3: u16 = 0x01CA;

/// What the station answers: its EAPOL-Key message, if it does.
fn hear(sta: &mut Sta, f: &[u8]) -> Option<Vec<u8>> {
    let (mut tx, mut n) = (vec![0u8; 512], 0);
    (sta.rx_frame(f, &mut tx, &mut n) == 1).then(|| tx[32..n as usize].to_vec())
}

fn is_m4(m: &[u8], replay: u64, ptk: &[u8; 48]) -> bool {
    let mut unsigned = m.to_vec();
    unsigned[81..97].fill(0);
    m.len() == 99
        && m[5..7] == 0x030Au16.to_be_bytes()
        && m[9..17] == replay.to_be_bytes()
        && m[81..97] == wifi_crypto::hmac_sha1(&ptk[..16], &unsigned)[..16]
}

fn handshake() {
    let mut sta = Sta::new(MAC, Some(some_bytes));
    sta.set_pmk(&PMK, b"weak");
    sta.set_ap(&AP);
    // Message 1 twice, as when our Message 2 is lost.
    hear(&mut sta, &key_message(M1, 1, &ANONCE, None)).expect("M2");
    let m2 = hear(&mut sta, &key_message(M1, 2, &ANONCE, None)).expect("M2 again");
    let ptk = derive_ptk(&PMK, &MAC, &AP, m2[17..49].first_chunk().unwrap(), &ANONCE);
    let before = keys_written();
    let m4 = hear(&mut sta, &key_message(M3, 3, &ANONCE, Some(&ptk))).expect("M4");
    assert!(is_m4(&m4, 3, &ptk) && sta.state == State::Connected);
    let installed = keys_written();
    assert!(installed > before);

    // Message 4 lost: Message 3 again, with a new count, is answered each time, and the keys aren't written again.
    for replay in 4..8 {
        let m4 = hear(&mut sta, &key_message(M3, replay, &ANONCE, Some(&ptk))).expect("M4 again");
        assert!(is_m4(&m4, replay, &ptk) && sta.state == State::Connected);
    }
    // An old one, one signed with another key, one changed on the way, and one of another handshake aren't, and don't
    // end the join.
    let mut other = ptk;
    other[0] ^= 1;
    let mut changed = key_message(M3, 9, &ANONCE, Some(&ptk));
    changed[32 + 60] ^= 1;
    for f in [
        key_message(M3, 7, &ANONCE, Some(&ptk)),
        key_message(M3, 9, &ANONCE, Some(&other)),
        changed,
        key_message(M3, 9, &[1; 32], Some(&ptk)),
    ] {
        assert!(hear(&mut sta, &f).is_none() && sta.state == State::Connected);
    }
    assert!(hear(&mut sta, &key_message(M3, 9, &ANONCE, Some(&ptk))).is_some());
    assert_eq!(keys_written(), installed, "the keys were installed again");

    // Before joining, a wrong one still fails, as with a wrong password.
    let mut sta = Sta::new(MAC, Some(some_bytes));
    sta.set_pmk(&PMK, b"weak");
    sta.set_ap(&AP);
    assert!(hear(&mut sta, &key_message(M3, 1, &ANONCE, Some(&ptk))).is_none() && sta.state == State::WaitM1);
    hear(&mut sta, &key_message(M1, 1, &ANONCE, None)).expect("M2");
    assert!(hear(&mut sta, &key_message(M3, 2, &ANONCE, Some(&other))).is_none() && sta.state == State::Failed);
}

/// The broadcast flag of a DHCP message in a frame.
fn broadcast(f: &[u8]) -> bool {
    let dhcp = &f[24 + 8 + 20 + 8..];
    assert_eq!(dhcp[236..240], [0x63, 0x82, 0x53, 0x63]);
    dhcp[10] & 0x80 != 0
}

fn dhcp() {
    let mut ip = WifiIp::new(MAC, AP, Some(some_bytes));
    let mut tx = vec![0u8; 2048];
    let n = ip.dhcp_start(&mut tx) as usize;
    assert!(!broadcast(&tx[..n]), "the first asks for an answer to our MAC");
    let mut now = 0;
    for retry in 1..=5 {
        assert_eq!(ip.poll(now + 1_999_999, &mut tx), 0);
        now += 2_000_000;
        let n = ip.poll(now, &mut tx) as usize;
        assert_eq!(broadcast(&tx[..n]), retry % 2 == 1);
    }
    assert!(ip.poll(now + 2_000_000, &mut tx) == 0 && ip.dhcp_state == Dhcp::Failed);

    // An offer and its acknowledgement, to our MAC rather than broadcast.
    let n = ip.dhcp_start(&mut tx) as usize;
    let answer = |kind: u8, xid: u32| {
        let mut d = vec![0u8; 240];
        d[0] = 2;
        d[4..8].copy_from_slice(&xid.to_be_bytes());
        d[16..20].copy_from_slice(&[192, 168, 2, 163]);
        d[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]);
        d.extend_from_slice(&[53, 1, kind, 54, 4, 192, 168, 2, 1, 255]);
        let mut f = vec![0x08, 0x02, 0, 0];
        f.extend_from_slice(&MAC);
        f.extend_from_slice(&AP);
        f.extend_from_slice(&AP);
        f.extend_from_slice(&[0, 0, 0xAA, 0xAA, 3, 0, 0, 0, 8, 0]);
        f.extend_from_slice(&[0x45, 0]);
        f.extend_from_slice(&(28 + d.len() as u16).to_be_bytes());
        f.extend_from_slice(&[0, 0, 0, 0, 64, 17, 0, 0, 192, 168, 2, 1, 192, 168, 2, 163, 0, 67, 0, 68]);
        f.extend_from_slice(&(8 + d.len() as u16).to_be_bytes());
        f.extend_from_slice(&[0, 0]);
        f.extend(d);
        f
    };
    assert!(n != 0);
    let (offer, ack) = (answer(2, ip.dhcp_xid), answer(5, ip.dhcp_xid));
    let mut len = 0;
    assert!(ip.early_filter(&offer) && ip.rx_frame(&offer, now, &mut tx, &mut len) == 1);
    assert!(!broadcast(&tx[..len as usize]) && ip.dhcp_offered_ip == 0xC0A8_02A3);
    assert!(ip.early_filter(&ack) && ip.rx_frame(&ack, now, &mut tx, &mut len) == 0);
    assert!(ip.ip == 0xC0A8_02A3 && ip.dhcp_state == Dhcp::Bound);
}

fn main() {
    handshake();
    dhcp();
    println!("OK");
}
