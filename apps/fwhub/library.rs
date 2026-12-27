// SPDX-License-Identifier: MIT
use crate::{
    json::Result,
    model::{self, Entry},
    storage::Store,
};
use kit::fat::Named;
pub const FAV_MAX: usize = 128;
#[derive(Clone, Copy)]
pub struct Favourite {
    pub id: [u8; 64],
    pub name: [u8; 80],
}
pub struct Favourites {
    pub items: [Favourite; FAV_MAX],
    pub count: usize,
}
impl Favourites {
    /// The low-RAM region survives app reloads, so never rely on its old contents.
    /// All fields are byte arrays or an integer count; zero is a valid empty value.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        unsafe {
            core::ptr::write_bytes(slot.as_mut_ptr(), 0, 1);
            slot.assume_init_mut()
        }
    }

    pub const fn new() -> Self {
        Self {
            items: [Favourite {
                id: [0; 64],
                name: [0; 80],
            }; FAV_MAX],
            count: 0,
        }
    }
    pub fn has(&self, id: &[u8; 64]) -> bool {
        self.items[..self.count].iter().any(|f| f.id == *id)
    }
    pub fn load(&mut self, s: &mut Store) -> Result<()> {
        self.count = 0;
        let Some(file) = s.volume.find(s.folder, b"FAVS    DAT")? else {
            return Ok(());
        };
        if file.size % 512 != 0 || file.size > (FAV_MAX as u32 + 1) * 512 {
            return Err("DAMAGED FAVOURITES");
        }
        let mut b = [0; 512];
        if !s.volume.read(&file, 0, &mut b)
            || &b[..8] != b"FWHFAV01"
            || model::crc32(&b[..508])
                != u32::from_le_bytes(b[508..].try_into().map_err(|_| "FAVOURITES")?)
        {
            return Err("DAMAGED FAVOURITES");
        }
        let count = u32::from_le_bytes(b[8..12].try_into().map_err(|_| "FAVOURITES")?) as usize;
        if count > FAV_MAX || file.size != (count as u32 + 1) * 512 {
            return Err("DAMAGED FAVOURITES");
        }
        for n in 0..count {
            if !s.volume.read(&file, (n as u32 + 1) * 512, &mut b)
                || model::crc32(&b[..508])
                    != u32::from_le_bytes(b[508..].try_into().map_err(|_| "FAVOURITES")?)
            {
                return Err("DAMAGED FAVOURITES");
            };
            self.items[n].id.copy_from_slice(&b[..64]);
            self.items[n].name.copy_from_slice(&b[64..144]);
        }
        self.count = count;
        Ok(())
    }
    pub fn toggle(&mut self, s: &mut Store, e: &Entry) -> Result<()> {
        let existing = self.items[..self.count].iter().position(|f| f.id == e.id);
        if existing.is_none() && self.count == FAV_MAX {
            return Err("FAVOURITES FULL");
        }
        let count = if existing.is_some() {
            self.count - 1
        } else {
            self.count + 1
        };
        let mut stage = s.stage(b"FAVS    TMP", (count as u32 + 1) * 512)?;
        let mut b = [0; 512];
        b[..8].copy_from_slice(b"FWHFAV01");
        b[8..12].copy_from_slice(&(count as u32).to_le_bytes());
        seal(&mut b);
        stage.push(&mut s.volume, &b)?;
        for i in 0..self.count {
            if existing == Some(i) {
                continue;
            }
            b.fill(0);
            b[..64].copy_from_slice(&self.items[i].id);
            b[64..144].copy_from_slice(&self.items[i].name);
            seal(&mut b);
            stage.push(&mut s.volume, &b)?;
        }
        if existing.is_none() {
            b.fill(0);
            b[..64].copy_from_slice(&e.id);
            b[64..144].copy_from_slice(&e.name);
            seal(&mut b);
            stage.push(&mut s.volume, &b)?;
        }
        s.finish(&mut stage)?;
        s.verify(&stage, None)?;
        s.publish(&stage, b"FAVS    DAT")?;
        self.load(s)
    }
}
fn seal(b: &mut [u8; 512]) {
    let crc = model::crc32(&b[..508]);
    b[508..].copy_from_slice(&crc.to_le_bytes());
}
#[derive(Clone, Copy)]
pub struct Download {
    pub id: [u8; 64],
    pub sha: [u8; 32],
}
pub struct Library {
    pub files: [Named; 40],
    pub versions: [Download; 40],
    pub count: usize,
    pub more: bool,
}
impl Library {
    pub const fn new() -> Self {
        Self {
            files: [Named::empty(); 40],
            versions: [Download {
                id: [0; 64],
                sha: [0; 32],
            }; 40],
            count: 0,
            more: false,
        }
    }
    pub fn load(&mut self, s: &mut Store) -> Result<()> {
        let (n, more) = s.slot_files(&mut self.files)?;
        self.count = n;
        self.more = more;
        for i in 0..n {
            self.versions[i] = Download {
                id: [0; 64],
                sha: [0; 32],
            };
            if let Some(e) = s.metadata(&self.files[i].file.name)? {
                self.versions[i] = Download {
                    id: e.id,
                    sha: e.sha,
                };
            }
        }
        Ok(())
    }
    pub fn delete(&mut self, s: &mut Store, alias: [u8; 8]) -> Result<()> {
        if !self.files[..self.count]
            .iter()
            .any(|f| f.file.name == alias)
        {
            return Err("SAVED FILE NOT FOUND");
        }
        let result = s.delete_package(&alias);
        let reload = self.load(s);
        result.and(reload)
    }
    pub fn saved(&self, e: &Entry) -> bool {
        self.versions[..self.count]
            .iter()
            .any(|v| v.id == e.id && v.sha == e.sha)
    }
    pub fn update(&self, e: &Entry) -> bool {
        !self.saved(e) && self.versions[..self.count].iter().any(|v| v.id == e.id)
    }
    pub fn entry(&self, s: &mut Store, i: usize) -> Result<Entry> {
        if i >= self.count {
            return Err("NO SAVED FILE");
        };
        if let Some(e) = s.metadata(&self.files[i].file.name)? {
            return Ok(e);
        }
        let mut e = Entry::new();
        model::set(&mut e.name, self.files[i].name());
        model::set(
            &mut e.description,
            b"Custom file on SD. Source and version unknown. Installer validates the package before writing flash.",
        );
        e.size = self.files[i].file.size;
        Ok(e)
    }
    pub fn package_exists(&self, id: &[u8; 64]) -> bool {
        self.versions[..self.count].iter().any(|v| v.id == *id)
    }
}
