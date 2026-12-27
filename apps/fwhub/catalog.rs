// SPDX-License-Identifier: MIT
use crate::{
    json::{Input, Json, Result},
    model::{self, Entry, MAX_ENTRIES, RECORD, text},
    storage::{CATALOG_NAME, IDX_NAME, Reader, Store},
};
use kit::fat::Entry as File;
#[derive(Clone, Copy)]
pub struct Index {
    pub name: [u8; 6],
    pub record: u16,
    pub installs: u32,
}
impl Index {
    pub const EMPTY: Self = Self {
        name: [0; 6],
        record: 0,
        installs: 0,
    };
}
pub struct Catalog {
    pub entries: [Index; MAX_ENTRIES],
    pub count: usize,
    pub file: Option<File>,
}
impl Catalog {
    pub const fn new() -> Self {
        Self {
            entries: [Index::EMPTY; MAX_ENTRIES],
            count: 0,
            file: None,
        }
    }
    pub fn load(&mut self, store: &mut Store) -> Result<()> {
        self.count = 0;
        self.file = store.catalogue()?;
        let Some(file) = self.file else { return Ok(()) };
        if file.size % RECORD as u32 != 0 || file.size as usize > MAX_ENTRIES * RECORD {
            return Err("DAMAGED CATALOG");
        }
        let count = file.size as usize / RECORD;
        for n in 0..count {
            let e = store.record(&file, n)?;
            let mut key = [0; 6];
            model::set(&mut key, &e.name);
            key.make_ascii_uppercase();
            let ix = Index {
                name: key,
                record: n as u16,
                installs: e.installs,
            };
            let mut at = self.count;
            while at > 0
                && (self.entries[at - 1].name > key
                    || self.entries[at - 1].name == key && {
                        let prev = store.record(&file, self.entries[at - 1].record as usize)?;
                        let mut a = prev.name;
                        let mut b = e.name;
                        a.make_ascii_uppercase();
                        b.make_ascii_uppercase();
                        a > b
                    })
            {
                self.entries[at] = self.entries[at - 1];
                at -= 1;
            }
            self.entries[at] = ix;
            self.count += 1;
        }
        Ok(())
    }
    pub fn has_popularity(&self) -> bool {
        self.entries[..self.count].iter().any(|e| e.installs > 0)
    }
    pub fn sort_indices(&self, list: &mut [u16], popular: bool) {
        list.sort_unstable_by(|a, b| {
            let alphabetical = a.cmp(b);
            if popular {
                self.entries[*b as usize]
                    .installs
                    .cmp(&self.entries[*a as usize].installs)
                    .then(alphabetical)
            } else {
                alphabetical
            }
        });
    }
    pub fn latest(&self, s: &mut Store, id: &[u8; 64]) -> Result<Option<Entry>> {
        for i in 0..self.count {
            let e = self.entry(s, i)?;
            if e.id == *id {
                return Ok(Some(e));
            }
        }
        Ok(None)
    }
    pub fn entry(&self, s: &mut Store, at: usize) -> Result<Entry> {
        if at >= self.count {
            return Err("NO CATALOG ENTRY");
        }
        s.record(
            &self.file.ok_or("NO CATALOG")?,
            self.entries[at].record as usize,
        )
    }
}
// Complete validation occurs before the previous catalogue is replaced.
#[inline(never)]
pub fn normalize(store: &mut Store, raw: File) -> Result<usize> {
    let mut stage = store.stage(IDX_NAME, (MAX_ENTRIES * RECORD) as u32)?;
    let mut j = Json::new(Reader::new(&mut store.volume, raw));
    let mut seen = [[0u8; 8]; MAX_ENTRIES];
    let mut count = 0;
    let mut total = 0;
    let mut list = false;
    let mut licensed = false;
    j.expect(b'{')?;
    if j.take(b'}')? {
        return Err("EMPTY CATALOG");
    }
    loop {
        let mut key = [0; 64];
        j.string(&mut key)?;
        j.expect(b':')?;
        match text(&key) {
            b"license" => {
                j.expect(b'{')?;
                if !j.take(b'}')? {
                    loop {
                        j.string(&mut key)?;
                        j.expect(b':')?;
                        if text(&key) == b"license" {
                            let mut val = [0; 32];
                            j.string(&mut val)?;
                            licensed = text(&val) == b"CC-BY-4.0";
                        } else {
                            j.skip()?;
                        }
                        if j.take(b'}')? {
                            break;
                        }
                        j.expect(b',')?;
                    }
                }
            }
            b"firmwares" => {
                if list {
                    return Err("DUPLICATE CATALOG LIST");
                }
                list = true;
                j.expect(b'[')?;
                if !j.take(b']')? {
                    loop {
                        total += 1;
                        if total > MAX_ENTRIES {
                            return Err("CATALOG TOO LARGE");
                        }
                        let (e, fm1) = model::parse_entry(&mut j)?;
                        if fm1 {
                            let mut h = crate::sha256::Sha256::new();
                            h.update(&e.id);
                            let mut key = [0; 8];
                            key.copy_from_slice(&h.finish()[..8]);
                            if seen[..count].contains(&key) {
                                return Err("DUPLICATE FIRMWARE ID");
                            }
                            seen[count] = key;
                            stage.push(j.input.volume, &e.encode())?;
                            count += 1;
                        }
                        if j.take(b']')? {
                            break;
                        }
                        j.expect(b',')?;
                    }
                }
            }
            _ => j.skip()?,
        }
        if j.take(b'}')? {
            break;
        }
        j.expect(b',')?;
    }
    j.end()?;
    if !list || !licensed || count == 0 {
        return Err("INVALID CATALOG");
    }
    store.finish(&mut stage)?;
    store.verify(&stage, None)?;
    store.publish(&stage, CATALOG_NAME)?;
    Ok(count)
}
// Maker's immutable release asset id is provided by current Hub records ("asset": "123 timestamp").
// Fallback: resolve a unique .fwsc asset with the exact catalogue size from the exact tagged release.
fn asset_id(e: &Entry) -> Option<&[u8]> {
    let id = text(&e.asset).split(|&c| c == b' ').next()?;
    (!id.is_empty() && id.iter().all(u8::is_ascii_digit)).then_some(id)
}
pub fn lookup_url(e: &Entry, out: &mut [u8]) -> Result<usize> {
    if !e.downloadable() {
        return Err("MAKER INSTALLER REQUIRED");
    }
    let mut n = 0;
    let mut put = |s: &[u8]| -> Result<()> {
        if n + s.len() >= out.len() {
            return Err("URL TOO LONG");
        }
        out[n..n + s.len()].copy_from_slice(s);
        n += s.len();
        Ok(())
    };
    put(b"https://api.github.com/repos/")?;
    put(text(&e.repo))?;
    if let Some(id) = asset_id(e) {
        put(b"/releases/assets/")?;
        put(id)?;
    } else {
        put(b"/releases/tags/")?;
        for &b in text(&e.tag) {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                put(&[b])?
            } else {
                put(&[
                    b'%',
                    b"0123456789ABCDEF"[(b >> 4) as usize],
                    b"0123456789ABCDEF"[(b & 15) as usize],
                ])?;
            }
        }
    }
    Ok(n)
}
fn asset<R: Input>(j: &mut Json<R>, e: &Entry, out: &mut [u8]) -> Result<bool> {
    let mut name = [0; 192];
    let mut url = [0; 1024];
    let mut size = 0;
    j.expect(b'{')?;
    if !j.take(b'}')? {
        loop {
            let mut k = [0; 64];
            j.string(&mut k)?;
            j.expect(b':')?;
            match text(&k) {
                b"name" => j.optional_string(&mut name)?,
                b"browser_download_url" => j.optional_string(&mut url)?,
                b"size" => size = j.uint()?,
                _ => j.skip()?,
            };
            if j.take(b'}')? {
                break;
            }
            j.expect(b',')?;
        }
    }
    if !text(&name).ends_with(b".fwsc") || size != e.size {
        return Ok(false);
    }
    let u = crate::http::parse_url(text(&url)).ok_or("INVALID ASSET URL")?;
    let repo = text(&e.repo);
    if u.host != b"github.com"
        || u.port != 443
        || !u.path.starts_with(b"/")
        || !u.path[1..].starts_with(repo)
        || !u.path[1 + repo.len()..].starts_with(b"/releases/download/")
    {
        return Err("ASSET REPOSITORY MISMATCH");
    }
    if text(&url).len() >= out.len() {
        return Err("ASSET URL TOO LONG");
    }
    out.fill(0);
    out[..text(&url).len()].copy_from_slice(text(&url));
    Ok(true)
}
pub fn resolve<R: Input>(j: &mut Json<R>, e: &Entry, out: &mut [u8]) -> Result<()> {
    if asset_id(e).is_some() {
        if !asset(j, e, out)? {
            return Err("ASSET SIZE MISMATCH");
        }
        j.end()?;
        return Ok(());
    }
    let mut matches = 0;
    let mut tag = [0; 128];
    j.expect(b'{')?;
    if !j.take(b'}')? {
        loop {
            let mut key = [0; 64];
            j.string(&mut key)?;
            j.expect(b':')?;
            match text(&key) {
                b"tag_name" => j.optional_string(&mut tag)?,
                b"assets" => {
                    j.expect(b'[')?;
                    if !j.take(b']')? {
                        let mut total = 0;
                        loop {
                            total += 1;
                            if total > 128 {
                                return Err("TOO MANY RELEASE ASSETS");
                            }
                            if asset(j, e, out)? {
                                matches += 1;
                            }
                            if j.take(b']')? {
                                break;
                            }
                            j.expect(b',')?;
                        }
                    }
                }
                _ => j.skip()?,
            };
            if j.take(b'}')? {
                break;
            }
            j.expect(b',')?;
        }
    }
    j.end()?;
    if tag != e.tag || matches != 1 {
        return Err("AMBIGUOUS MAKER PACKAGE");
    }
    Ok(())
}
