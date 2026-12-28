// SPDX-License-Identifier: MIT
//! The settings' file on the card (kit/settings.rs), read and written. The card is open while these are called.
use kit::fat::files::{Fail, Files};
use kit::settings::{FILE, MOST, Settings};

/// The card's settings, or the ones without a file.
pub fn read(files: &mut Files) -> Settings {
    let mut text = [0; MOST];
    let n = files.read(FILE, 0, &mut text).unwrap_or(0);
    Settings::read(&text[..n])
}

pub fn write(files: &mut Files, s: &Settings) -> Result<(), Fail> {
    match files.create(FILE, false) {
        Ok(()) | Err(Fail::Exists) => {}
        Err(e) => return Err(e),
    }
    let mut text = [0; 64];
    let n = s.write(&mut text);
    files.write(FILE, 0, &text[..n])?;
    files.truncate(FILE, n as u32)?;
    Ok(files.flush()?)
}
