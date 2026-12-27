// SPDX-License-Identifier: MIT
//! SNTP supplies wall time, not authenticated time. Persisted bounds detect rollback;
//! HTTPS still verifies the complete chain and hostname. No RTC or insecure TLS mode.
pub const BUILD_FLOOR: u32 = 1797292800; // 2026-12-15 00:00 UTC
pub fn reply(b: &[u8], nonce: [u8; 8], floor: u32) -> Option<u32> {
    if b.len() < 48
        || b[0] >> 6 == 3
        || !matches!(b[0] & 7, 4)
        || !matches!((b[0] >> 3) & 7, 3 | 4)
        || !(1..=15).contains(&b[1])
        || b[24..32] != nonce
    {
        return None;
    }
    let ntp = u32::from_be_bytes(b[40..44].try_into().ok()?);
    let unix = ntp.checked_sub(2208988800)?;
    // Bound implausible future responses and reject time older than the persisted lower bound.
    (unix >= floor.max(BUILD_FLOOR) && unix <= BUILD_FLOOR + 5 * 366 * 86400).then_some(unix)
}
