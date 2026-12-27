// SPDX-License-Identifier: MIT
//! One-shot browser installer request. The installer still requires a physical hold to confirm.
use crate::fat::{Error, Volume};
pub const RETURN_TO_SLOTS: i32 = 0x46574c44;
pub const RETURN_TO_BROWSER: i32 = 0x46574252;
pub const NAME: &[u8; 11] = b"LOADREQ DAT";
pub fn encode(alias: [u8; 8]) -> [u8; 512] {
    let mut b = [0; 512];
    b[..8].copy_from_slice(b"FWSELECT");
    b[8..16].copy_from_slice(&alias);
    let crc = crate::mboot::formats::crc32(u32::MAX, &b[..508]) ^ u32::MAX;
    b[508..].copy_from_slice(&crc.to_le_bytes());
    b
}
pub fn decode(b: &[u8; 512]) -> Option<[u8; 8]> {
    if &b[..8] != b"FWSELECT"
        || crate::mboot::formats::crc32(u32::MAX, &b[..508]) ^ u32::MAX
            != u32::from_le_bytes(b[508..].try_into().ok()?)
    {
        return None;
    }
    let mut id = [0; 8];
    id.copy_from_slice(&b[8..16]);
    if !id
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || b"_~ -".contains(b))
    {
        return None;
    }
    Some(id)
}
pub fn take(v: &mut Volume) -> Result<Option<[u8; 8]>, Error> {
    let mut dir = v.root();
    for name in [b"MBOOT      ", b"APPS       ", b"FWHUB      "] {
        if v.folder(&mut dir, name, "NO FOLDER").is_err() {
            return Ok(None);
        }
    }
    let Some(f) = v.find(dir, NAME)? else {
        return Ok(None);
    };
    let mut b = [0; 512];
    let valid = f.size == 512 && v.read(&f, 0, &mut b);
    v.remove(dir, NAME)?;
    v.commit()?;
    Ok(if valid { decode(&b) } else { None })
}
