// SPDX-License-Identifier: MIT
use crate::{
    json::Result,
    model::{self, Entry},
    slotfile,
    storage::{self, Stage, Store},
};
use kit::fat::Entry as File;
pub fn begin(s: &mut Store, size: u32) -> Result<Stage> {
    if size == 0 || size > crate::request::MAX_FILE {
        return Err("FILE SIZE LIMIT 2 MIB");
    }
    if s.slots_used()? >= 37 {
        return Err("SLOTS FULL. KEEP ROOM FOR BACKUPS");
    }
    s.stage(storage::GET_NAME, size)
}
pub fn finish(s: &mut Store, stage: &mut Stage, name: &[u8]) -> Result<[u8; 8]> {
    if stage.size != stage.capacity {
        return Err("INCOMPLETE UPLOAD");
    }
    let file = s.finish(stage)?;
    s.verify(stage, None)?;
    let package = slotfile::inspect_package(&mut s.volume, &file, 1)
        .ok_or("NOT A VALID FM-1 .FWSC PACKAGE")?;
    let alias = s.available_alias()?;
    let mut e = Entry::new();
    let name = if name.len() >= 5 && name[name.len() - 5..].eq_ignore_ascii_case(b".fwsc") {
        &name[..name.len() - 5]
    } else {
        name
    };
    model::set(&mut e.name, name);
    model::set(&mut e.version, b"custom");
    model::set(&mut e.kind, b"custom");
    model::set(&mut e.author, b"Custom / source not verified");
    model::set(&mut e.description,b"Custom firmware imported by the owner. Not verified against The Firmware Hub. Saved with a SHA-256 read-back check. The installer validates firmware before writing flash.");
    e.id[..7].copy_from_slice(b"custom-");
    e.id[7..15].copy_from_slice(&alias);
    model::set(&mut e.identity, kit::fat::until_zero(&package.identity));
    e.sha = stage.sha.clone().finish();
    e.size = stage.size;
    s.publish_package(stage, &e, &alias)?;
    kit::log!("custom package saved: ", stage.size, " bytes");
    Ok(alias)
}
pub fn copy(
    s: &mut Store,
    file: &File,
    name: &[u8],
    mut progress: impl FnMut(u32, u32) -> bool,
) -> Result<[u8; 8]> {
    let mut stage = begin(s, file.size)?;
    let mut block = [0; 512];
    let mut offset = 0;
    while offset < file.size {
        let n = (file.size - offset).min(512) as usize;
        if !s.volume.read(file, offset, &mut block[..n]) {
            return Err("SOURCE READ ERROR");
        }
        stage.push(&mut s.volume, &block[..n])?;
        offset += n as u32;
        kit::app::feed();
        if !progress(offset, file.size) {
            return Err("IMPORT CANCELLED");
        }
    }
    finish(s, &mut stage, name)
}
