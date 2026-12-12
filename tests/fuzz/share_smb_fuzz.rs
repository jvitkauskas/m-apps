// SPDX-License-Identifier: MIT
//! libFuzzer: apps/share/smb.rs's Server on any messages, over a few small files in memory, as serve.rs hands them on.
//! The input is messages, each after its 2-byte length (little-endian). Nothing may read or write outside a message
//! or the answer's buffer (a slice's bounds check panics), and no answer may be longer than its buffer.
//!
//! The first byte: bit 0 signs in first (NEGOTIATE, SESSION_SETUP twice, TREE_CONNECT), to the card or, with bit 1, to
//! IPC$; bit 2 puts the session's and tree's ids into each message's header, so random messages reach the commands.
#![no_main]
#[macro_use]
#[path = "target.rs"]
mod target;
#[allow(dead_code)]
#[path = "../../apps/share/smb.rs"]
mod smb;

use smb::{Fs, MAX_IO, Server, Stat, Status, status::*};
use std::collections::BTreeMap;

/// serve.rs's MSG_MAX.
const OUT: usize = MAX_IO as usize + 1024;
const FILE_MOST: u64 = 4096;
const ENTRIES_MOST: usize = 32;

fn parent(p: &str) -> &str {
    p.rfind('/').map(|i| &p[..i]).unwrap_or("")
}

/// Files (Some) and folders (None) by path, a few KB at most.
struct MemFs(BTreeMap<String, Option<Vec<u8>>>);

impl MemFs {
    fn stat_of(n: &Option<Vec<u8>>) -> Stat {
        Stat { dir: n.is_none(), size: n.as_ref().map_or(0, |f| f.len() as u64), time: 0, id: 1 }
    }
    fn file(&mut self, p: &str) -> Result<&mut Vec<u8>, Status> {
        self.0.get_mut(p).ok_or(OBJECT_NAME_NOT_FOUND)?.as_mut().ok_or(FILE_IS_A_DIRECTORY)
    }
}

impl Fs for MemFs {
    fn stat(&mut self, path: &str) -> Result<Stat, Status> {
        self.0.get(path).map(MemFs::stat_of).ok_or(OBJECT_NAME_NOT_FOUND)
    }
    fn list(&mut self, path: &str, cursor: &mut u32, each: &mut dyn FnMut(&str, &Stat) -> bool) -> Result<(), Status> {
        if !matches!(self.0.get(path), Some(None)) {
            return Err(OBJECT_PATH_NOT_FOUND);
        }
        let kids: Vec<(String, Stat)> = self.0.iter().filter(|(k, _)| !k.is_empty() && parent(k) == path)
            .map(|(k, n)| (k[k.rfind('/').map_or(0, |i| i + 1)..].to_string(), MemFs::stat_of(n))).collect();
        for (name, st) in kids.iter().skip(*cursor as usize) {
            if !each(name, st) {
                return Ok(());
            }
            *cursor += 1;
        }
        Ok(())
    }
    fn read(&mut self, path: &str, offset: u64, to: &mut [u8]) -> Result<usize, Status> {
        let f = self.file(path)?;
        let at = offset.min(f.len() as u64) as usize;
        let n = (f.len() - at).min(to.len());
        to[..n].copy_from_slice(&f[at..at + n]);
        Ok(n)
    }
    fn write(&mut self, path: &str, offset: u64, from: &[u8]) -> Result<(), Status> {
        let f = self.file(path)?;
        let end = offset.checked_add(from.len() as u64).filter(|e| *e <= FILE_MOST).ok_or(DISK_FULL)? as usize;
        if f.len() < end {
            f.resize(end, 0);
        }
        f[offset as usize..end].copy_from_slice(from);
        Ok(())
    }
    fn create(&mut self, path: &str, dir: bool) -> Result<(), Status> {
        if !matches!(self.0.get(parent(path)), Some(None)) {
            return Err(OBJECT_PATH_NOT_FOUND);
        }
        if self.0.contains_key(path) {
            return Err(OBJECT_NAME_COLLISION);
        }
        if self.0.len() >= ENTRIES_MOST {
            return Err(DISK_FULL);
        }
        self.0.insert(path.to_string(), if dir { None } else { Some(Vec::new()) });
        Ok(())
    }
    fn truncate(&mut self, path: &str, size: u64) -> Result<(), Status> {
        if size > FILE_MOST {
            return Err(DISK_FULL);
        }
        self.file(path)?.resize(size as usize, 0);
        Ok(())
    }
    fn remove(&mut self, path: &str) -> Result<(), Status> {
        if path.is_empty() || !self.0.contains_key(path) {
            return Err(OBJECT_NAME_NOT_FOUND);
        }
        if self.0.keys().any(|k| !k.is_empty() && k != path && parent(k) == path) {
            return Err(DIRECTORY_NOT_EMPTY);
        }
        self.0.remove(path);
        Ok(())
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Status> {
        if !self.0.contains_key(from) || from.is_empty() {
            return Err(OBJECT_NAME_NOT_FOUND);
        }
        if self.0.contains_key(to) {
            return Err(OBJECT_NAME_COLLISION);
        }
        if !matches!(self.0.get(parent(to)), Some(None)) || to.starts_with(&format!("{from}/")) {
            return Err(OBJECT_PATH_NOT_FOUND);
        }
        let moved: Vec<String> =
            self.0.keys().filter(|k| *k == from || k.starts_with(&format!("{from}/"))).cloned().collect();
        for k in moved {
            let n = self.0.remove(&k).unwrap_or(None);
            self.0.insert(format!("{to}{}", &k[from.len()..]), n);
        }
        Ok(())
    }
    fn space(&mut self) -> (u64, u64) {
        (1 << 30, 1 << 29)
    }
}

/// A request header: the command, its id, tree and session.
fn header(cmd: u16, id: u64, tree: u32, session: u64) -> Vec<u8> {
    let mut h = vec![0u8; 64];
    h[..4].copy_from_slice(b"\xfeSMB");
    h[4] = 64;
    h[12..14].copy_from_slice(&cmd.to_le_bytes());
    h[24..32].copy_from_slice(&id.to_le_bytes());
    h[36..40].copy_from_slice(&tree.to_le_bytes());
    h[40..48].copy_from_slice(&session.to_le_bytes());
    h
}

fn sign_in(server: &mut Server, fs: &mut MemFs, out: &mut [u8], ipc: bool) -> (u64, u32) {
    let mut m = header(0, 0, 0, 0);
    m.extend_from_slice(&[36, 0, 1, 0]);
    m.extend_from_slice(&[0; 32]);
    m.extend_from_slice(&0x0210u16.to_le_bytes());
    server.message(fs, &m, out);
    let setup = |kind: u8, session: u64| {
        let mut m = header(1, kind as u64, 0, session);
        let mut b = vec![0u8; 24];
        b[0] = 25;
        let tok = [b"NTLMSSP\0".as_slice(), &[kind, 0, 0, 0], &[0; 40]].concat();
        b[12..14].copy_from_slice(&88u16.to_le_bytes());
        b[14..16].copy_from_slice(&(tok.len() as u16).to_le_bytes());
        m.extend_from_slice(&b);
        m.extend_from_slice(&tok);
        m
    };
    server.message(fs, &setup(1, 0), out);
    let session = u64::from_le_bytes(out[40..48].try_into().unwrap_or([0; 8]));
    server.message(fs, &setup(3, session), out);
    let path: Vec<u8> = (if ipc { "\\\\x\\IPC$" } else { "\\\\x\\CARD" }).encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut m = header(3, 3, 0, session);
    m.extend_from_slice(&[9, 0, 0, 0, 72, 0, path.len() as u8, 0]);
    m.extend_from_slice(&path);
    server.message(fs, &m, out);
    (session, u32::from_le_bytes(out[36..40].try_into().unwrap_or([0; 4])))
}

fuzz!(|data| {
    let [flags, rest @ ..] = data else { return };
    let mut rest: &[u8] = rest;
    let mut fs = MemFs(BTreeMap::new());
    fs.0.insert(String::new(), None);
    fs.0.insert("samples".into(), None);
    fs.0.insert("samples/kick.wav".into(), Some((0..200u8).collect()));
    fs.0.insert("notes.txt".into(), Some(b"hello".to_vec()));
    let mut server = Box::new(Server::new());
    server.now = 134_000_000_000_000_000;
    let mut out = vec![0u8; OUT];
    let (session, tree) = if flags & 1 != 0 { sign_in(&mut server, &mut fs, &mut out, flags & 2 != 0) } else { (0, 0) };
    for _ in 0..24 {
        let [a, b, more @ ..] = rest else { break };
        let n = usize::from(u16::from_le_bytes([*a, *b])).min(more.len());
        let mut m = more[..n].to_vec();
        rest = &more[n..];
        if flags & 4 != 0 && m.len() >= 64 && m[..4] == *b"\xfeSMB" {
            m[36..40].copy_from_slice(&tree.to_le_bytes());
            m[40..48].copy_from_slice(&session.to_le_bytes());
        }
        let got = server.message(&mut fs, &m, &mut out);
        assert!(got <= out.len());
    }
});
