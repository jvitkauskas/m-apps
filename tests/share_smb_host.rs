// SPDX-License-Identifier: MIT
//! apps/share/smb.rs on a computer: a whole guest session as macOS has one, through Server::message, over files in
//! memory: the upgrade from SMB1, NEGOTIATE, SESSION_SETUP (SPNEGO and NTLMSSP), the shares (CARD, IPC$, and one that
//! isn't), the shares' list over srvsvc, files written and read back in pieces, folders listed with wildcards across
//! replies, information asked for and set (renames, deletes, a new end of file), compound requests, FLUSH, running
//! out of handles, and every request cut short at every length.
#[allow(dead_code)]
#[path = "../apps/share/smb.rs"]
mod smb;

use smb::{Fs, HANDLES, MAX_IO, Server, Stat, Status, status::*};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

static FAILED: AtomicBool = AtomicBool::new(false);

macro_rules! check {
    ($x:expr) => {
        if !($x) {
            println!("{}:{}: {}", file!(), line!(), stringify!($x));
            FAILED.store(true, Ordering::Relaxed);
        }
    };
}

/// The reply buffer serve.rs gives the server (MSG_MAX).
const OUT: usize = MAX_IO as usize + 1024;
const HDR: usize = 64;
const BUFFER_TOO_SMALL: Status = 0xC000_0023;

// --- files in memory ---------------------------------------------------------------------------------------------

/// Files (Some) and folders (None) by path, as the card's are: "" is the root, `/` between names.
#[derive(Default)]
struct MemFs {
    nodes: BTreeMap<String, Option<Vec<u8>>>,
    flushes: u32,
}

fn parent(p: &str) -> &str {
    p.rfind('/').map(|i| &p[..i]).unwrap_or("")
}

impl MemFs {
    fn new() -> MemFs {
        let mut fs = MemFs::default();
        fs.nodes.insert(String::new(), None);
        fs
    }
    fn file(&self, p: &str) -> Option<&Vec<u8>> {
        self.nodes.get(p)?.as_ref()
    }
    fn stat_of(p: &str, n: &Option<Vec<u8>>) -> Stat {
        let id = p.bytes().fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(u64::from(b)));
        Stat { dir: n.is_none(), size: n.as_ref().map_or(0, |f| f.len() as u64), time: 134_000_000_000_000_000, id }
    }
}

impl Fs for MemFs {
    fn stat(&mut self, path: &str) -> Result<Stat, Status> {
        self.nodes.get(path).map(|n| MemFs::stat_of(path, n)).ok_or(OBJECT_NAME_NOT_FOUND)
    }
    fn list(&mut self, path: &str, cursor: &mut u32, each: &mut dyn FnMut(&str, &Stat) -> bool) -> Result<(), Status> {
        match self.nodes.get(path) {
            Some(None) => {}
            Some(Some(_)) => return Err(NOT_A_DIRECTORY),
            None => return Err(OBJECT_PATH_NOT_FOUND),
        }
        let kids: Vec<(String, Stat)> = self.nodes.iter()
            .filter(|(k, _)| !k.is_empty() && parent(k) == path)
            .map(|(k, n)| (k[k.rfind('/').map_or(0, |i| i + 1)..].to_string(), MemFs::stat_of(k, n)))
            .collect();
        for (name, st) in kids.iter().skip(*cursor as usize) {
            if !each(name, st) {
                return Ok(());
            }
            *cursor += 1;
        }
        Ok(())
    }
    fn read(&mut self, path: &str, offset: u64, to: &mut [u8]) -> Result<usize, Status> {
        let f = self.nodes.get(path).ok_or(OBJECT_NAME_NOT_FOUND)?.as_ref().ok_or(FILE_IS_A_DIRECTORY)?;
        let at = (offset as usize).min(f.len());
        let n = (f.len() - at).min(to.len());
        to[..n].copy_from_slice(&f[at..at + n]);
        Ok(n)
    }
    fn write(&mut self, path: &str, offset: u64, from: &[u8]) -> Result<(), Status> {
        let f = self.nodes.get_mut(path).ok_or(OBJECT_NAME_NOT_FOUND)?.as_mut().ok_or(FILE_IS_A_DIRECTORY)?;
        let end = offset as usize + from.len();
        if f.len() < end {
            f.resize(end, 0);
        }
        f[offset as usize..end].copy_from_slice(from);
        Ok(())
    }
    fn create(&mut self, path: &str, dir: bool) -> Result<(), Status> {
        if !matches!(self.nodes.get(parent(path)), Some(None)) {
            return Err(OBJECT_PATH_NOT_FOUND);
        }
        if self.nodes.contains_key(path) {
            return Err(OBJECT_NAME_COLLISION);
        }
        self.nodes.insert(path.to_string(), if dir { None } else { Some(Vec::new()) });
        Ok(())
    }
    fn truncate(&mut self, path: &str, size: u64) -> Result<(), Status> {
        let f = self.nodes.get_mut(path).ok_or(OBJECT_NAME_NOT_FOUND)?.as_mut().ok_or(FILE_IS_A_DIRECTORY)?;
        f.resize(size as usize, 0);
        Ok(())
    }
    fn remove(&mut self, path: &str) -> Result<(), Status> {
        if path.is_empty() || !self.nodes.contains_key(path) {
            return Err(OBJECT_NAME_NOT_FOUND);
        }
        if self.nodes.keys().any(|k| !k.is_empty() && k != path && parent(k) == path) {
            return Err(DIRECTORY_NOT_EMPTY);
        }
        self.nodes.remove(path);
        Ok(())
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Status> {
        if !self.nodes.contains_key(from) {
            return Err(OBJECT_NAME_NOT_FOUND);
        }
        if self.nodes.contains_key(to) {
            return Err(OBJECT_NAME_COLLISION);
        }
        if !matches!(self.nodes.get(parent(to)), Some(None)) {
            return Err(OBJECT_PATH_NOT_FOUND);
        }
        // the node and, for a folder, all under it
        let moved: Vec<String> =
            self.nodes.keys().filter(|k| *k == from || k.starts_with(&format!("{from}/"))).cloned().collect();
        for k in moved {
            let n = self.nodes.remove(&k).unwrap_or(None);
            self.nodes.insert(format!("{to}{}", &k[from.len()..]), n);
        }
        Ok(())
    }
    fn space(&mut self) -> (u64, u64) {
        (32 << 30, 16 << 30)
    }
    fn flush(&mut self) {
        self.flushes += 1;
    }
}

// --- requests ----------------------------------------------------------------------------------------------------

fn rd16(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}
fn rd32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn rd64(b: &[u8], o: usize) -> u64 {
    u64::from(rd32(b, o)) | u64::from(rd32(b, o + 4)) << 32
}
fn w16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn w32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn w64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}
fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}
fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

const NEGOTIATE: u16 = 0;
const SESSION_SETUP: u16 = 1;
const LOGOFF: u16 = 2;
const TREE_CONNECT: u16 = 3;
const CREATE: u16 = 5;
const CLOSE: u16 = 6;
const FLUSH: u16 = 7;
const READ: u16 = 8;
const WRITE: u16 = 9;
const IOCTL: u16 = 11;
const CANCEL: u16 = 12;
const ECHO: u16 = 13;
const QUERY_DIRECTORY: u16 = 14;
const QUERY_INFO: u16 = 16;
const SET_INFO: u16 = 17;

const RELATED: u32 = 0x4;
const OPEN: u32 = 1;
const MAKE: u32 = 2;
const OPEN_IF: u32 = 3;
const OVERWRITE_IF: u32 = 5;
const DIR: u32 = 0x1;
const NOT_DIR: u32 = 0x40;
const DELETE_ON_CLOSE: u32 = 0x1000;

type Fid = [u8; 16];
const CHAINED: Fid = [0xFF; 16];

fn header(cmd: u16, flags: u32, id: u64, tree: u32, session: u64) -> Vec<u8> {
    let mut h = vec![0u8; HDR];
    h[..4].copy_from_slice(b"\xfeSMB");
    w16(&mut h, 4, 64);
    w16(&mut h, 12, cmd);
    w16(&mut h, 14, 1);
    w32(&mut h, 16, flags);
    w64(&mut h, 24, id);
    w32(&mut h, 36, tree);
    w64(&mut h, 40, session);
    h
}

/// A body of `fixed` bytes (StructureSize `size`), then `buf`, which starts at HDR + fixed.
fn body(size: u16, fixed: usize, buf: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; fixed];
    w16(&mut b, 0, size);
    b.extend_from_slice(buf);
    b
}

fn negotiate(dialects: &[u16]) -> Vec<u8> {
    let d: Vec<u8> = dialects.iter().flat_map(|d| d.to_le_bytes()).collect();
    let mut b = body(36, 36, &d);
    w16(&mut b, 2, dialects.len() as u16);
    b
}
fn session_setup(blob: &[u8]) -> Vec<u8> {
    let mut b = body(25, 24, blob);
    w16(&mut b, 12, (HDR + 24) as u16);
    w16(&mut b, 14, blob.len() as u16);
    b
}
fn tree_connect(path: &str) -> Vec<u8> {
    let p = utf16(path);
    let mut b = body(9, 8, &p);
    w16(&mut b, 4, (HDR + 8) as u16);
    w16(&mut b, 6, p.len() as u16);
    b
}
fn create(name: &str, disposition: u32, options: u32) -> Vec<u8> {
    let n = utf16(name);
    let mut b = body(57, 56, if n.is_empty() { &[0] } else { &n });
    w32(&mut b, 24, 0x0012_019F);
    w32(&mut b, 36, disposition);
    w32(&mut b, 40, options);
    w16(&mut b, 44, (HDR + 56) as u16);
    w16(&mut b, 46, n.len() as u16);
    b
}
fn close(fid: Fid, flags: u16) -> Vec<u8> {
    let mut b = body(24, 24, &[]);
    w16(&mut b, 2, flags);
    b[8..24].copy_from_slice(&fid);
    b
}
fn read(fid: Fid, offset: u64, len: u32) -> Vec<u8> {
    let mut b = body(49, 48, &[0]);
    w32(&mut b, 4, len);
    w64(&mut b, 8, offset);
    b[16..32].copy_from_slice(&fid);
    b
}
fn write(fid: Fid, offset: u64, data: &[u8]) -> Vec<u8> {
    let mut b = body(49, 48, data);
    w16(&mut b, 2, (HDR + 48) as u16);
    w32(&mut b, 4, data.len() as u32);
    w64(&mut b, 8, offset);
    b[16..32].copy_from_slice(&fid);
    b
}
fn query_directory(fid: Fid, class: u8, flags: u8, pattern: &str, max: u32) -> Vec<u8> {
    let p = utf16(pattern);
    let mut b = body(33, 32, &p);
    b[2] = class;
    b[3] = flags;
    b[8..24].copy_from_slice(&fid);
    w16(&mut b, 24, (HDR + 32) as u16);
    w16(&mut b, 26, p.len() as u16);
    w32(&mut b, 28, max);
    b
}
fn query_info(fid: Fid, kind: u8, class: u8, max: u32) -> Vec<u8> {
    let mut b = body(41, 40, &[]);
    b[2] = kind;
    b[3] = class;
    w32(&mut b, 4, max);
    b[24..40].copy_from_slice(&fid);
    b
}
fn set_info(fid: Fid, kind: u8, class: u8, data: &[u8]) -> Vec<u8> {
    let mut b = body(33, 32, data);
    b[2] = kind;
    b[3] = class;
    w32(&mut b, 4, data.len() as u32);
    w16(&mut b, 8, (HDR + 32) as u16);
    b[16..32].copy_from_slice(&fid);
    b
}
/// FileRenameInformation (class 10).
fn rename_to(to: &str, replace: bool) -> Vec<u8> {
    let n = utf16(to);
    let mut d = vec![0u8; 20];
    d[0] = replace as u8;
    w32(&mut d, 16, n.len() as u32);
    d.extend_from_slice(&n);
    d
}
fn flush(fid: Fid) -> Vec<u8> {
    let mut b = body(24, 24, &[]);
    b[8..24].copy_from_slice(&fid);
    b
}
fn ioctl(fid: Fid, code: u32, input: &[u8], max_out: u32) -> Vec<u8> {
    let mut b = body(57, 56, input);
    w32(&mut b, 4, code);
    b[8..24].copy_from_slice(&fid);
    w32(&mut b, 24, (HDR + 56) as u32);
    w32(&mut b, 28, input.len() as u32);
    w32(&mut b, 44, max_out);
    w32(&mut b, 48, 1);
    b
}

fn status(r: &[u8]) -> Status {
    rd32(r, 8)
}

struct Client {
    server: Box<Server>,
    fs: MemFs,
    id: u64,
    session: u64,
    tree: u32,
    /// Every message sent, to send again cut short.
    sent: Vec<Vec<u8>>,
}

impl Client {
    fn new() -> Client {
        let mut server = Box::new(Server::new());
        server.now = 134_100_000_000_000_000;
        Client { server, fs: MemFs::new(), id: 0, session: 0, tree: 0, sent: Vec::new() }
    }

    fn raw(&mut self, m: &[u8]) -> Vec<u8> {
        self.sent.push(m.to_vec());
        let mut out = vec![0u8; OUT];
        let n = self.server.message(&mut self.fs, m, &mut out);
        check!(n <= OUT);
        out.truncate(n);
        out
    }

    fn call(&mut self, cmd: u16, body: &[u8]) -> Vec<u8> {
        self.id += 1;
        let mut m = header(cmd, 0, self.id, self.tree, self.session);
        m.extend_from_slice(body);
        let r = self.raw(&m);
        if !r.is_empty() {
            check!(r[..4] == *b"\xfeSMB" && rd32(&r, 16) & 1 == 1 && rd16(&r, 12) == cmd && rd64(&r, 24) == self.id);
        }
        r
    }

    /// Negotiated, signed in as a guest and connected to the card.
    fn ready() -> Client {
        let mut c = Client::new();
        c.call(NEGOTIATE, &negotiate(&[0x0202, 0x0210]));
        let r = c.call(SESSION_SETUP, &session_setup(&spnego(&ntlm_negotiate())));
        c.session = rd64(&r, 40);
        c.call(SESSION_SETUP, &session_setup(&spnego_resp(&ntlm_auth())));
        c.connect("\\\\fm-1.local\\CARD");
        c
    }

    fn connect(&mut self, path: &str) -> Vec<u8> {
        let r = self.call(TREE_CONNECT, &tree_connect(path));
        if status(&r) == SUCCESS {
            self.tree = rd32(&r, 36);
        }
        r
    }

    /// CREATE: its status and handle.
    fn open(&mut self, name: &str, disposition: u32, options: u32) -> (Status, Fid) {
        let r = self.call(CREATE, &create(name, disposition, options));
        let mut fid = [0u8; 16];
        if status(&r) == SUCCESS {
            fid.copy_from_slice(&r[HDR + 64..HDR + 80]);
        }
        (status(&r), fid)
    }

    fn shut(&mut self, fid: Fid) -> Status {
        status(&self.call(CLOSE, &close(fid, 0)))
    }

    fn put_file(&mut self, name: &str, data: &[u8]) {
        let (st, fid) = self.open(name, OVERWRITE_IF, NOT_DIR);
        check!(st == SUCCESS);
        for (k, piece) in data.chunks(MAX_IO as usize).enumerate() {
            let r = self.call(WRITE, &write(fid, (k * MAX_IO as usize) as u64, piece));
            check!(status(&r) == SUCCESS && rd32(&r, HDR + 4) as usize == piece.len());
        }
        check!(self.shut(fid) == SUCCESS);
    }

    /// Every name a folder lists, `max` bytes a reply, until NO_MORE_FILES; and the replies it took.
    fn names(&mut self, dir: &str, pattern: &str, max: u32) -> (Vec<String>, usize, Status) {
        let (st, fid) = self.open(dir, OPEN, DIR);
        check!(st == SUCCESS);
        let (mut names, mut replies, mut last) = (Vec::new(), 0, SUCCESS);
        for _ in 0..100 {
            let r = self.call(QUERY_DIRECTORY, &query_directory(fid, 37, 0, pattern, max));
            last = status(&r);
            if last != SUCCESS {
                break;
            }
            replies += 1;
            let len = rd32(&r, HDR + 4) as usize;
            check!(len <= max as usize);
            names.extend(entries(&r[HDR + 8..HDR + 8 + len]));
        }
        self.shut(fid);
        (names, replies, last)
    }
}

/// FileIdBothDirectoryInformation entries' names.
fn entries(mut b: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    loop {
        let nl = rd32(b, 60) as usize;
        let units: Vec<u16> = b[104..104 + nl].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        names.push(String::from_utf16_lossy(&units));
        let next = rd32(b, 0) as usize;
        if next == 0 {
            return names;
        }
        check!(next % 8 == 0);
        b = &b[next..];
    }
}

fn ntlm_negotiate() -> Vec<u8> {
    let mut t = b"NTLMSSP\0".to_vec();
    t.extend_from_slice(&1u32.to_le_bytes());
    t.extend_from_slice(&0xE208_8297u32.to_le_bytes());
    t.extend_from_slice(&[0; 16]);
    t
}
/// An AUTHENTICATE with an empty user, as a guest signs in.
fn ntlm_auth() -> Vec<u8> {
    let mut t = vec![0u8; 72];
    t[..8].copy_from_slice(b"NTLMSSP\0");
    w32(&mut t, 8, 3);
    w32(&mut t, 40, 72);
    t
}
/// NegTokenInit around a token (its DER lengths aren't read).
fn spnego(tok: &[u8]) -> Vec<u8> {
    let mut b = vec![0x60, 0x48, 0x06, 0x06, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x02, 0xa0, 0x3e];
    b.extend_from_slice(tok);
    b
}
fn spnego_resp(tok: &[u8]) -> Vec<u8> {
    let mut b = vec![0xa1, 0x81, 0x50, 0x30, 0x81, 0x4d, 0xa2, 0x4b, 0x04, 0x49];
    b.extend_from_slice(tok);
    b
}

/// A DER length at b[at]: (length, bytes it took).
fn der(b: &[u8], at: usize) -> (usize, usize) {
    match b[at] {
        n @ 0..=0x7f => (n as usize, 1),
        0x81 => (b[at + 1] as usize, 2),
        _ => ((b[at + 1] as usize) << 8 | b[at + 2] as usize, 3),
    }
}

// --- the tests ---------------------------------------------------------------------------------------------------

fn session() -> Client {
    let mut c = Client::new();
    // SMB1's NEGOTIATE naming SMB 2.???: an SMB2 answer, dialect 0x02FF, with the SPNEGO offer.
    let mut smb1 = b"\xffSMB\x72".to_vec();
    smb1.extend_from_slice(&[0; 27]);
    smb1.extend_from_slice(b"\x02NT LM 0.12\0\x02SMB 2.002\0\x02SMB 2.???\0");
    let r = c.raw(&smb1);
    check!(r.get(..4) == Some(b"\xfeSMB") && status(&r) == SUCCESS && rd16(&r, HDR + 4) == 0x02FF);
    let (so, sl) = (rd16(&r, HDR + 56) as usize, rd16(&r, HDR + 58) as usize);
    check!(so + sl <= r.len() && r.get(so) == Some(&0x60) && has(&r[so..so + sl], &[0x2b, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37]));
    let mut only2 = b"\xffSMB\x72".to_vec();
    only2.extend_from_slice(&[0; 27]);
    only2.extend_from_slice(b"\x02SMB 2.002\0");
    check!(rd16(&c.raw(&only2), HDR + 4) == 0x0202);
    let mut old = b"\xffSMB\x72".to_vec();
    old.extend_from_slice(&[0; 27]);
    old.extend_from_slice(b"\x02NT LM 0.12\0");
    check!(c.raw(&old).is_empty());

    // NEGOTIATE: the highest of 2.0.2 and 2.1, none of SMB 3.
    let r = c.call(NEGOTIATE, &negotiate(&[0x0202, 0x0210, 0x0300, 0x0311]));
    check!(status(&r) == SUCCESS && rd16(&r, HDR + 4) == 0x0210);
    check!(rd32(&r, HDR + 28) == MAX_IO && rd32(&r, HDR + 32) == MAX_IO && rd32(&r, HDR + 36) == MAX_IO);
    check!(status(&c.call(NEGOTIATE, &negotiate(&[0x0300, 0x0302]))) == NOT_SUPPORTED);
    check!(rd16(&c.call(NEGOTIATE, &negotiate(&[0x0202])), HDR + 4) == 0x0202);

    // Nothing but NEGOTIATE, SESSION_SETUP and ECHO before signing in.
    check!(status(&c.call(TREE_CONNECT, &tree_connect("\\\\x\\CARD"))) == USER_SESSION_DELETED);
    check!(status(&c.call(ECHO, &body(4, 4, &[]))) == SUCCESS);
    check!(status(&c.call(SESSION_SETUP, &session_setup(&[0x60, 3, 1, 2, 3]))) == LOGON_FAILURE);

    // SESSION_SETUP: NEGOTIATE in SPNEGO, a CHALLENGE in a NegTokenResp, whose DER lengths add up.
    let r = c.call(SESSION_SETUP, &session_setup(&spnego(&ntlm_negotiate())));
    check!(status(&r) == MORE_PROCESSING_REQUIRED);
    let session = rd64(&r, 40);
    check!(session != 0);
    let (bo, bl) = (rd16(&r, HDR + 4) as usize, rd16(&r, HDR + 6) as usize);
    check!(bo == HDR + 8 && bo + bl == r.len());
    let blob = &r[bo..];
    check!(blob[0] == 0xa1);
    let (len, took) = der(blob, 1);
    check!(1 + took + len == bl);
    let at = blob.windows(8).position(|w| w == b"NTLMSSP\0");
    check!(at.is_some_and(|i| rd32(blob, i + 8) == 2));
    if let Some(i) = at {
        // the target info lies inside the token
        let (tl, to) = (rd16(blob, i + 40) as usize, rd32(blob, i + 44) as usize);
        check!(i + to + tl <= bl);
    }
    // NTLMSSP on its own gets it on its own.
    let r = c.call(SESSION_SETUP, &session_setup(&ntlm_negotiate()));
    check!(status(&r) == MORE_PROCESSING_REQUIRED && r.get(HDR + 8..HDR + 16) == Some(b"NTLMSSP\0"));
    let session2 = rd64(&r, 40);
    check!(session2 != session);

    // AUTHENTICATE: a guest, with SPNEGO's accept-completed.
    c.session = session2;
    let r = c.call(SESSION_SETUP, &session_setup(&spnego_resp(&ntlm_auth())));
    check!(status(&r) == SUCCESS && rd16(&r, HDR + 2) == 1);
    check!(r[HDR + 8..] == [0xa1, 0x07, 0x30, 0x05, 0xa0, 0x03, 0x0a, 0x01, 0x00]);
    // another session's id is refused
    c.session = session2 + 1;
    check!(status(&c.call(TREE_CONNECT, &tree_connect("\\\\x\\CARD"))) == USER_SESSION_DELETED);
    c.session = session2;

    // The card and IPC$, by any case; a share that isn't, refused.
    let r = c.connect("\\\\192.168.2.163\\CARD");
    check!(status(&r) == SUCCESS && rd32(&r, 36) == 1 && r[HDR + 2] == 1);
    let r = c.connect("\\\\fm-1.local\\card");
    check!(status(&r) == SUCCESS && rd32(&r, 36) == 1);
    let r = c.connect("\\\\fm-1.local\\IPC$");
    check!(status(&r) == SUCCESS && rd32(&r, 36) == 2 && r[HDR + 2] == 2);
    check!(status(&c.connect("\\\\fm-1.local\\MUSIC")) == BAD_NETWORK_NAME);
    check!(status(&c.connect("")) == BAD_NETWORK_NAME);

    // CANCEL has no answer; LOGOFF ends the session.
    check!(c.call(CANCEL, &body(4, 4, &[])).is_empty());
    check!(status(&c.call(LOGOFF, &body(4, 4, &[]))) == SUCCESS);
    check!(status(&c.connect("\\\\x\\CARD")) == USER_SESSION_DELETED);
    c
}

/// An RPC bind for srvsvc 3.0: one context with NDR, or with NDR64 only.
fn rpc_bind(ndr: bool) -> Vec<u8> {
    let mut b = vec![5, 0, 11, 3, 0x10, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0];
    b.extend_from_slice(&[0xb8, 0x10, 0xb8, 0x10, 0, 0, 0, 0, 1, 0, 0, 0]);
    b.extend_from_slice(&[0, 0, 1, 0]);
    b.extend_from_slice(&[0xc8, 0x4f, 0x32, 0x4b, 0x70, 0x16, 0xd3, 0x01, 0x12, 0x78, 0x5a, 0x47, 0xbf, 0x6e, 0xe1, 0x88]);
    b.extend_from_slice(&[3, 0, 0, 0]);
    if ndr {
        b.extend_from_slice(&[0x04, 0x5d, 0x88, 0x8a, 0xeb, 0x1c, 0xc9, 0x11, 0x9f, 0xe8, 0x08, 0x00, 0x2b, 0x10, 0x48, 0x60]);
        b.extend_from_slice(&[2, 0, 0, 0]);
    } else {
        b.extend_from_slice(&[0x33, 0x05, 0x71, 0x71, 0xba, 0xbe, 0x37, 0x49, 0x83, 0x19, 0xb5, 0xdb, 0xef, 0x9c, 0xcc, 0x36]);
        b.extend_from_slice(&[1, 0, 0, 0]);
    }
    let n = b.len() as u16;
    w16(&mut b, 8, n);
    b
}
/// NetrShareEnumAll at `level`, for server "\\fm-1.local", or opnum another.
fn rpc_call(opnum: u16, level: u32) -> Vec<u8> {
    let mut b = vec![5, 0, 0, 3, 0x10, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    b.extend_from_slice(&opnum.to_le_bytes());
    let name = utf16("\\\\fm-1.local\0");
    let chars = (name.len() / 2) as u32;
    for v in [0x0002_0000u32, chars, 0, chars] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&name);
    while b.len() % 4 != 0 {
        b.push(0);
    }
    for v in [level, level, 0x0002_0004, 0, 0, 0xFFFF_FFFF, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    let n = b.len() as u16;
    w16(&mut b, 8, n);
    b
}

fn shares() {
    let mut c = Client::ready();
    c.connect("\\\\fm-1.local\\IPC$");
    check!(c.open("lsarpc", OPEN, 0).0 == OBJECT_NAME_NOT_FOUND);
    let (st, pipe) = c.open("srvsvc", OPEN, 0);
    check!(st == SUCCESS);
    // QUERY_INFO's FileStandardInformation, as macOS asks before writing
    let r = c.call(QUERY_INFO, &query_info(pipe, 1, 5, 24));
    check!(status(&r) == SUCCESS && rd32(&r, HDR + 4) == 24);
    check!(status(&c.call(QUERY_INFO, &query_info(pipe, 1, 4, 40))) == NOT_SUPPORTED);
    // READ with nothing written: the end
    check!(status(&c.call(READ, &read(pipe, 0, 1024))) == END_OF_FILE);

    // WRITE the bind, READ the bind_ack: the context accepted with NDR, at \PIPE\srvsvc.
    let bind = rpc_bind(true);
    let r = c.call(WRITE, &write(pipe, 0, &bind));
    check!(status(&r) == SUCCESS && rd32(&r, HDR + 4) as usize == bind.len());
    // a small READ gets part of it, and says there's more
    let r = c.call(READ, &read(pipe, 0, 16));
    check!(status(&r) == BUFFER_OVERFLOW && rd32(&r, HDR + 4) == 16);
    let first = r[HDR + 16..].to_vec();
    let r = c.call(READ, &read(pipe, 0, 1024));
    check!(status(&r) == SUCCESS);
    let mut ack = first;
    ack.extend_from_slice(&r[HDR + 16..]);
    check!(ack[0] == 5 && ack[2] == 12 && rd16(&ack, 8) as usize == ack.len() && rd32(&ack, 12) == 2);
    check!(has(&ack, b"\\PIPE\\srvsvc\0"));
    let at = ack.len() - 24;
    check!(rd16(&ack, at) == 0 && ack[at + 4..at + 8] == [0x04, 0x5d, 0x88, 0x8a]);
    check!(status(&c.call(READ, &read(pipe, 0, 1024))) == END_OF_FILE);
    // NDR64 alone: the context refused (provider rejection, transfer syntaxes)
    c.call(WRITE, &write(pipe, 0, &rpc_bind(false)));
    let r = c.call(READ, &read(pipe, 0, 1024));
    let nak = &r[HDR + 16..];
    check!(nak[2] == 12 && rd16(nak, nak.len() - 24) == 2 && rd16(nak, nak.len() - 22) == 2);

    // NetrShareEnumAll over FSCTL_PIPE_TRANSCEIVE: CARD (a disk) and IPC$ (IPC), with remarks at level 1.
    let r = c.call(IOCTL, &ioctl(pipe, 0x0011_C017, &rpc_call(15, 1), 4280));
    check!(status(&r) == SUCCESS);
    let (oo, oc) = (rd32(&r, HDR + 32) as usize, rd32(&r, HDR + 36) as usize);
    check!(oo + oc == r.len());
    let resp = &r[oo..];
    check!(resp[2] == 2 && rd16(resp, 8) as usize == oc && rd32(resp, 12) == 3 && rd32(resp, 16) as usize == oc - 24);
    check!(rd32(resp, 24) == 1 && rd32(resp, 24 + 12) == 2);
    check!(has(resp, &utf16("CARD\0")) && has(resp, &utf16("IPC$\0")) && has(resp, &utf16("FM-1 card\0")));
    check!(has(resp, &0x8000_0003u32.to_le_bytes()));
    check!(rd32(resp, oc - 4) == 0); // WERR_OK
    // level 0: names only
    let r = c.call(IOCTL, &ioctl(pipe, 0x0011_C017, &rpc_call(15, 0), 4280));
    let resp = &r[rd32(&r, HDR + 32) as usize..];
    check!(rd32(resp, 24) == 0 && has(resp, &utf16("CARD\0")) && !has(resp, &utf16("FM-1 card")));
    // a smaller answer asked for: cut to it
    let r = c.call(IOCTL, &ioctl(pipe, 0x0011_C017, &rpc_call(15, 1), 40));
    check!(status(&r) == SUCCESS && rd32(&r, HDR + 36) == 40);
    // another call: a fault, nca_s_op_rng_error
    let r = c.call(IOCTL, &ioctl(pipe, 0x0011_C017, &rpc_call(16, 1), 4280));
    let resp = &r[rd32(&r, HDR + 32) as usize..];
    check!(resp[2] == 3 && rd32(resp, 24) == 0x1c01_0002);
    // DFS referrals: not a DFS server; an unknown code: not supported
    check!(status(&c.call(IOCTL, &ioctl(pipe, 0x0006_0194, &[0; 8], 4096))) == FS_DRIVER_REQUIRED);
    check!(status(&c.call(IOCTL, &ioctl(pipe, 0x0009_00A4, &[], 4096))) == NOT_SUPPORTED);
    check!(c.shut(pipe) == SUCCESS);
    check!(status(&c.call(IOCTL, &ioctl(pipe, 0x0011_C017, &rpc_call(15, 1), 4280))) == FILE_CLOSED);

    // the pipe's call on the card's tree: refused
    c.connect("\\\\fm-1.local\\CARD");
    c.put_file("a.txt", b"x");
    let (_, f) = c.open("a.txt", OPEN, 0);
    check!(status(&c.call(IOCTL, &ioctl(f, 0x0011_C017, &rpc_call(15, 1), 4280))) == INVALID_DEVICE_REQUEST);
    check!(c.open("srvsvc", OPEN, 0).0 == OBJECT_NAME_NOT_FOUND);
}

fn pattern(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..n).map(|_| { x = x.wrapping_mul(1_103_515_245).wrapping_add(12345); (x >> 16) as u8 }).collect()
}

fn files() {
    let mut c = Client::ready();
    // a folder; making it again collides
    let r = c.call(CREATE, &create("samples", MAKE, DIR));
    check!(status(&r) == SUCCESS && rd32(&r, HDR + 4) == 2 && rd32(&r, HDR + 56) & 0x10 != 0);
    let fid: Fid = r[HDR + 64..HDR + 80].try_into().unwrap_or([0; 16]);
    c.shut(fid);
    check!(matches!(c.fs.nodes.get("samples"), Some(None)));
    check!(c.open("samples", MAKE, DIR).0 == OBJECT_NAME_COLLISION);

    // a file bigger than one WRITE, in pieces, closed with its facts asked for
    let data = pattern(MAX_IO as usize * 2 + 7000, 1);
    let flushes = c.fs.flushes;
    let (st, fid) = c.open("\\samples\\kick.wav", MAKE, NOT_DIR);
    check!(st == SUCCESS);
    for (k, piece) in data.chunks(MAX_IO as usize).enumerate() {
        let r = c.call(WRITE, &write(fid, (k * MAX_IO as usize) as u64, piece));
        check!(status(&r) == SUCCESS);
    }
    let r = c.call(CLOSE, &close(fid, 1));
    check!(status(&r) == SUCCESS && rd16(&r, HDR + 2) == 1 && rd64(&r, HDR + 48) == data.len() as u64);
    check!(c.fs.flushes > flushes);
    check!(c.fs.file("samples/kick.wav") == Some(&data));

    // read back in pieces: never more than MAX_IO a READ, the same bytes, then the end
    let (st, fid) = c.open("samples\\kick.wav", OPEN, 0);
    check!(st == SUCCESS);
    let mut back = Vec::new();
    while back.len() < data.len() {
        let r = c.call(READ, &read(fid, back.len() as u64, 65536));
        check!(status(&r) == SUCCESS);
        let n = rd32(&r, HDR + 4) as usize;
        check!(n > 0 && n <= MAX_IO as usize && r[HDR + 2] as usize == HDR + 16);
        back.extend_from_slice(&r[HDR + 16..HDR + 16 + n]);
        if n == 0 {
            break;
        }
    }
    check!(back == data);
    check!(status(&c.call(READ, &read(fid, data.len() as u64, 100))) == END_OF_FILE);
    let r = c.call(READ, &read(fid, 10, 5));
    check!(r[HDR + 16..] == data[10..15]);

    // QUERY_INFO
    let r = c.call(QUERY_INFO, &query_info(fid, 1, 5, 24)); // standard
    check!(status(&r) == SUCCESS && rd64(&r, HDR + 8 + 8) == data.len() as u64 && r[HDR + 8 + 21] == 0);
    let r = c.call(QUERY_INFO, &query_info(fid, 1, 18, 4096)); // all, with the name
    check!(status(&r) == SUCCESS && has(&r, &utf16("\\samples\\kick.wav")));
    let r = c.call(QUERY_INFO, &query_info(fid, 1, 18, 104)); // all, cut short: says so
    check!(status(&r) == BUFFER_OVERFLOW && rd32(&r, HDR + 4) == 104);
    check!(status(&c.call(QUERY_INFO, &query_info(fid, 1, 4, 10))) == INFO_LENGTH_MISMATCH);
    let r = c.call(QUERY_INFO, &query_info(fid, 1, 34, 56)); // network open
    check!(status(&r) == SUCCESS && rd64(&r, HDR + 8 + 40) == data.len() as u64);
    let r = c.call(QUERY_INFO, &query_info(fid, 2, 1, 4096)); // volume: the label
    check!(status(&r) == SUCCESS && has(&r, &utf16("CARD")));
    let r = c.call(QUERY_INFO, &query_info(fid, 2, 3, 24)); // size: 4 KB units
    check!(status(&r) == SUCCESS && rd64(&r, HDR + 8) == (32 << 30) / 4096 && rd64(&r, HDR + 16) == (16 << 30) / 4096);
    let r = c.call(QUERY_INFO, &query_info(fid, 2, 5, 4096)); // attributes
    check!(status(&r) == SUCCESS && has(&r, &utf16("FAT32")));
    check!(status(&c.call(QUERY_INFO, &query_info(fid, 9, 9, 4096))) == NOT_SUPPORTED);
    c.shut(fid);
    check!(status(&c.call(READ, &read(fid, 0, 10))) == FILE_CLOSED);
    check!(c.shut(fid) == FILE_CLOSED);

    // names: missing, missing folder, streams, wildcards, dots; a leading or trailing \ is fine
    check!(c.open("nope.wav", OPEN, 0).0 == OBJECT_NAME_NOT_FOUND);
    check!(c.open("nodir\\x.wav", OPEN, 0).0 == OBJECT_PATH_NOT_FOUND);
    check!(c.open("nodir\\x.wav", MAKE, 0).0 == OBJECT_PATH_NOT_FOUND);
    check!(c.open("samples\\kick.wav:AFP_AfpInfo", OPEN, 0).0 == OBJECT_NAME_NOT_FOUND);
    for bad in ["a*b", "a?b", "..\\x", "samples\\..\\x", "a\\\\b", "x|y", ".", "samples\\."] {
        check!(c.open(bad, OPEN_IF, 0).0 == OBJECT_NAME_INVALID);
    }
    let (st, f) = c.open("samples\\", OPEN, DIR);
    check!(st == SUCCESS);
    c.shut(f);
    let bad_utf16: Vec<u8> = vec![0x00, 0xD8, b'a', 0];
    let mut b = create("", OPEN, 0);
    b.truncate(56);
    w16(&mut b, 46, 4);
    b.extend_from_slice(&bad_utf16);
    check!(status(&c.call(CREATE, &b)) == OBJECT_NAME_INVALID);
    let long = "x".repeat(300);
    check!(c.open(&long, OPEN_IF, 0).0 == OBJECT_NAME_INVALID);

    // a folder isn't a file, and the other way round
    check!(c.open("samples", OPEN, NOT_DIR).0 == FILE_IS_A_DIRECTORY);
    check!(c.open("samples\\kick.wav", OPEN, DIR).0 == NOT_A_DIRECTORY);
    check!(c.open("samples", OVERWRITE_IF, 0).0 == FILE_IS_A_DIRECTORY);
    let (_, d) = c.open("samples", OPEN, DIR);
    check!(status(&c.call(READ, &read(d, 0, 10))) == INVALID_DEVICE_REQUEST);
    check!(status(&c.call(WRITE, &write(d, 0, b"x"))) == INVALID_DEVICE_REQUEST);
    check!(status(&c.call(SET_INFO, &set_info(d, 1, 20, &5u64.to_le_bytes()))) == INVALID_PARAMETER);
    c.shut(d);
    // the root can't be made or opened as a file to write
    check!(c.open("", OPEN, DIR).0 == SUCCESS);

    // overwriting: emptied, "overwritten"
    let r = c.call(CREATE, &create("samples\\kick.wav", OVERWRITE_IF, NOT_DIR));
    check!(status(&r) == SUCCESS && rd32(&r, HDR + 4) == 3 && rd64(&r, HDR + 48) == 0);
    c.shut(r[HDR + 64..HDR + 80].try_into().unwrap_or([0; 16]));
    check!(c.fs.file("samples/kick.wav").is_some_and(|f| f.is_empty()));
    // a WRITE whose data runs past the message
    let (_, f) = c.open("samples\\kick.wav", OPEN, 0);
    let mut w = write(f, 0, b"abc");
    w32(&mut w, 4, 100);
    check!(status(&c.call(WRITE, &w)) == INVALID_PARAMETER);
    // a WRITE past the end grows the file with zeros
    c.call(WRITE, &write(f, 10, b"end"));
    check!(c.fs.file("samples/kick.wav").map(|f| f.as_slice()) == Some(&b"\0\0\0\0\0\0\0\0\0\0end"[..]));
    // FLUSH asks the files to be made safe
    let flushes = c.fs.flushes;
    check!(status(&c.call(FLUSH, &flush(f))) == SUCCESS && c.fs.flushes == flushes + 1);
    c.shut(f);
}

fn folders() {
    let mut c = Client::ready();
    c.open("many", MAKE, DIR);
    for i in 0..30 {
        c.fs.nodes.insert(format!("many/f{i:02}.wav"), Some(vec![0; i]));
    }
    c.fs.nodes.insert("many/notes.txt".into(), Some(b"hi".to_vec()));
    c.fs.nodes.insert("many/sub".into(), None);

    // all of it, a few entries a reply: each once, with . and .. first
    let (names, replies, last) = c.names("many", "*", 600);
    check!(last == NO_MORE_FILES && replies > 3);
    check!(names.len() == 34 && names[0] == "." && names[1] == "..");
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    check!(sorted.len() == 34 && names.contains(&"notes.txt".to_string()) && names.contains(&"sub".to_string()));
    // in one reply
    let (names, replies, _) = c.names("many", "*", 65536);
    check!(names.len() == 34 && replies == 1);
    // wildcards, ignoring case
    check!(c.names("many", "*.WAV", 65536).0.len() == 30);
    check!(c.names("many", "f1?.wav", 65536).0 == (10..20).map(|i| format!("f{i}.wav")).collect::<Vec<_>>());
    check!(c.names("many", "K?CK*", 65536).1 == 0);
    check!(c.names("many", "NOTES.TXT", 65536).0 == ["notes.txt"]);
    check!(c.names("many", "*s*", 65536).0 == ["notes.txt", "sub"]);
    let (names, replies, last) = c.names("many", "zzz", 65536);
    check!(names.is_empty() && replies == 0 && last == NO_SUCH_FILE);
    // an empty folder: . and .. alone
    c.open("empty", MAKE, DIR);
    check!(c.names("empty", "*", 65536).0 == [".", ".."]);

    let (_, d) = c.open("many", OPEN, DIR);
    // one entry asked for; then restarting from the top
    let r = c.call(QUERY_DIRECTORY, &query_directory(d, 37, 0x02, "*", 65536));
    check!(entries(&r[HDR + 8..]) == ["."]);
    let r = c.call(QUERY_DIRECTORY, &query_directory(d, 37, 0x02, "*", 65536));
    check!(entries(&r[HDR + 8..]) == [".."]);
    let r = c.call(QUERY_DIRECTORY, &query_directory(d, 37, 0x01 | 0x02, "*", 65536));
    check!(entries(&r[HDR + 8..]) == ["."]);
    // room for no entry
    check!(status(&c.call(QUERY_DIRECTORY, &query_directory(d, 37, 0x01, "*", 50))) == BUFFER_TOO_SMALL);
    // the other classes, and one that isn't
    for class in [1u8, 2, 3, 12, 38] {
        let r = c.call(QUERY_DIRECTORY, &query_directory(d, class, 0x01, "*", 65536));
        check!(status(&r) == SUCCESS && has(&r, &utf16("notes.txt")));
    }
    check!(status(&c.call(QUERY_DIRECTORY, &query_directory(d, 99, 0x01, "*", 65536))) == INVALID_INFO_CLASS);
    c.shut(d);
    let (_, f) = c.open("many\\notes.txt", OPEN, 0);
    check!(status(&c.call(QUERY_DIRECTORY, &query_directory(f, 37, 0, "*", 65536))) == INVALID_PARAMETER);
    c.shut(f);
}

fn changes() {
    let mut c = Client::ready();
    c.open("s", MAKE, DIR);
    c.put_file("s\\kick.wav", b"kick");
    c.put_file("s\\snare.wav", b"snare");

    // rename
    let (_, f) = c.open("s\\kick.wav", OPEN, 0);
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 10, &rename_to("s\\kick2.wav", false)))) == SUCCESS);
    check!(c.fs.file("s/kick2.wav") == Some(&b"kick".to_vec()) && c.fs.file("s/kick.wav").is_none());
    // the handle follows the new name
    let r = c.call(QUERY_INFO, &query_info(f, 1, 18, 4096));
    check!(has(&r, &utf16("\\s\\kick2.wav")));
    // over another: refused without replace, done with it (macOS saves this way: .crswap, then a rename over)
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 10, &rename_to("s\\snare.wav", false)))) == OBJECT_NAME_COLLISION);
    check!(c.fs.file("s/snare.wav") == Some(&b"snare".to_vec()));
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 10, &rename_to("s\\snare.wav", true)))) == SUCCESS);
    check!(c.fs.file("s/snare.wav") == Some(&b"kick".to_vec()) && c.fs.file("s/kick2.wav").is_none());
    // FileRenameInformation type 2 (class 65), its flags a word
    let mut d = rename_to("s\\snare2.wav", false);
    d[0..4].copy_from_slice(&0u32.to_le_bytes());
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 65, &d))) == SUCCESS && c.fs.file("s/snare2.wav").is_some());
    // only the case changes
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 10, &rename_to("s\\Snare2.wav", false)))) == SUCCESS);
    check!(c.fs.file("s/Snare2.wav").is_some() && c.fs.file("s/snare2.wav").is_none());
    // over a folder, even with replace: refused; to a bad name: refused
    c.open("s\\dir", MAKE, DIR);
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 10, &rename_to("s\\dir", true)))) == ACCESS_DENIED);
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 10, &rename_to("s\\a*b", true)))) == OBJECT_NAME_INVALID);

    // a new end of file
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 20, &2u64.to_le_bytes()))) == SUCCESS);
    check!(c.fs.file("s/Snare2.wav") == Some(&b"ki".to_vec()));
    // times and attributes: taken, nothing changes
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 4, &[0; 40]))) == SUCCESS);
    check!(status(&c.call(SET_INFO, &set_info(f, 3, 0, &[0; 20]))) == SUCCESS);
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 99, &[0; 8]))) == NOT_SUPPORTED);
    // deleted when closed
    check!(status(&c.call(SET_INFO, &set_info(f, 1, 13, &[1]))) == SUCCESS);
    check!(c.fs.file("s/Snare2.wav").is_some());
    let r = c.call(QUERY_INFO, &query_info(f, 1, 5, 24));
    check!(r[HDR + 8 + 20] == 1);
    c.shut(f);
    check!(!c.fs.nodes.contains_key("s/Snare2.wav"));
    // deleting and then not
    c.put_file("s\\keep.wav", b"k");
    let (_, f) = c.open("s\\keep.wav", OPEN, 0);
    c.call(SET_INFO, &set_info(f, 1, 13, &[1]));
    c.call(SET_INFO, &set_info(f, 1, 64, &0u32.to_le_bytes()));
    c.shut(f);
    check!(c.fs.file("s/keep.wav").is_some());

    // a folder with something in it can't be deleted; an empty one can; the root never
    let (_, d) = c.open("s", OPEN, DIR);
    check!(status(&c.call(SET_INFO, &set_info(d, 1, 13, &[1]))) == DIRECTORY_NOT_EMPTY);
    c.shut(d);
    check!(c.fs.nodes.contains_key("s"));
    let (_, d) = c.open("s\\dir", OPEN, DIR);
    check!(status(&c.call(SET_INFO, &set_info(d, 1, 13, &[1]))) == SUCCESS);
    c.shut(d);
    check!(!c.fs.nodes.contains_key("s/dir"));
    let (_, root) = c.open("", OPEN, DIR);
    check!(status(&c.call(SET_INFO, &set_info(root, 1, 13, &[1]))) == ACCESS_DENIED);
    c.shut(root);
    // delete on close from CREATE's options
    let (st, f) = c.open("s\\tmp.wav", MAKE, NOT_DIR | DELETE_ON_CLOSE);
    check!(st == SUCCESS && c.fs.nodes.contains_key("s/tmp.wav"));
    c.shut(f);
    check!(!c.fs.nodes.contains_key("s/tmp.wav"));
    // and a folder renamed takes what's in it
    let (_, d) = c.open("s", OPEN, DIR);
    check!(status(&c.call(SET_INFO, &set_info(d, 1, 10, &rename_to("t", false)))) == SUCCESS);
    c.shut(d);
    check!(c.fs.file("t/keep.wav").is_some() && !c.fs.nodes.contains_key("s"));
}

/// Messages chained: each one's NextCommand, the related ones flagged, 8-aligned.
fn chain(parts: &[(u16, bool, Vec<u8>)], id: u64, tree: u32, session: u64) -> Vec<u8> {
    let mut m = Vec::new();
    for (k, (cmd, related, b)) in parts.iter().enumerate() {
        let start = m.len();
        let (t, s) = if *related { (u32::MAX, u64::MAX) } else { (tree, session) };
        m.extend(header(*cmd, if *related { RELATED } else { 0 }, id + k as u64, t, s));
        m.extend_from_slice(b);
        if k + 1 < parts.len() {
            while m.len() % 8 != 0 {
                m.push(0);
            }
            let next = (m.len() - start) as u32;
            w32(&mut m, start + 20, next);
        }
    }
    m
}

/// A compound reply's parts: (command, status, the part).
fn replies(r: &[u8]) -> Vec<(u16, Status, Vec<u8>)> {
    let (mut at, mut out) = (0, Vec::new());
    loop {
        let next = rd32(r, at + 20) as usize;
        let end = if next == 0 { r.len() } else { at + next };
        out.push((rd16(r, at + 12), rd32(r, at + 8), r[at..end.min(r.len())].to_vec()));
        if next == 0 || end >= r.len() {
            return out;
        }
        check!(next % 8 == 0);
        at = end;
    }
}

fn compound() {
    let mut c = Client::ready();
    let data = pattern(5000, 2);
    c.put_file("loop.wav", &data);
    // CREATE + READ + CLOSE, as macOS reads a small file
    let m = chain(&[(CREATE, false, create("loop.wav", OPEN, 0)), (READ, true, read(CHAINED, 0, 8192)),
        (CLOSE, true, close(CHAINED, 0))], 100, c.tree, c.session);
    let r = c.raw(&m);
    let parts = replies(&r);
    check!(parts.len() == 3);
    check!(parts.iter().map(|p| (p.0, p.1)).collect::<Vec<_>>() == [(CREATE, SUCCESS), (READ, SUCCESS), (CLOSE, SUCCESS)]);
    check!(parts.iter().all(|p| rd64(&p.2, 40) == c.session && rd32(&p.2, 36) == c.tree));
    check!(parts.get(1).is_some_and(|p| p.2[HDR + 16..HDR + 16 + 5000] == data[..]));
    check!(parts.iter().skip(1).all(|p| rd32(&p.2, 16) & RELATED != 0));
    // the handle was closed
    check!(c.server_handles_free());
    // CREATE + QUERY_INFO + CLOSE on a name that isn't there: the error carried, CLOSE has no handle
    let m = chain(&[(CREATE, false, create("gone.wav", OPEN, 0)), (QUERY_INFO, true, query_info(CHAINED, 1, 5, 24)),
        (CLOSE, true, close(CHAINED, 0))], 200, c.tree, c.session);
    let parts = replies(&c.raw(&m));
    check!(parts.iter().map(|p| p.1).collect::<Vec<_>>() == [OBJECT_NAME_NOT_FOUND, OBJECT_NAME_NOT_FOUND, FILE_CLOSED]);
    // two READs of MAX_IO in one message, then a CREATE: whatever doesn't fit isn't answered, nothing panics
    let (_, f) = c.open("loop.wav", OPEN, 0);
    c.put_file("big.wav", &pattern(MAX_IO as usize * 2, 3));
    let (_, g) = c.open("big.wav", OPEN, 0);
    // The second READ's length leaves 0 to 944 bytes for the CREATEs after it: some room, but not enough for an answer.
    for second in (0..=MAX_IO).step_by(4).filter(|n| *n <= 900 || *n >= MAX_IO - 8) {
        let m = chain(&[(READ, false, read(g, 0, MAX_IO)), (READ, false, read(g, 0, second)),
            (CREATE, false, create("loop.wav", OPEN, 0)), (QUERY_INFO, true, query_info(CHAINED, 1, 18, 4096)),
            (CLOSE, true, close(CHAINED, 0))], 300, c.tree, c.session);
        let r = c.raw(&m);
        check!(r.len() <= OUT && replies(&r).len() >= 2);
    }
    c.shut(f);
    c.shut(g);
    // a NextCommand that ends inside the next header, or inside this one: what came before answered, no panic
    for next in [1u32, 18, 63] {
        let mut m = chain(&[(ECHO, false, body(4, 4, &[])), (ECHO, false, body(4, 4, &[]))], 400, c.tree, c.session);
        w32(&mut m, 20, next);
        let r = c.raw(&m);
        check!(replies(&r).len() == 1);
        let mut m = chain(&[(ECHO, false, body(4, 4, &[]))], 401, c.tree, c.session);
        w32(&mut m, 20, 72 + next);
        m.extend_from_slice(&[0xfe, b'S', b'M', b'B']);
        m.resize(72 + next as usize + 70, 0);
        check!(c.raw(&m).len() <= OUT);
    }
}

impl Client {
    /// Whether every handle is free: CREATE succeeds HANDLES times, and those are closed again.
    fn server_handles_free(&mut self) -> bool {
        let mut fids = Vec::new();
        for _ in 0..HANDLES {
            let (st, fid) = self.open("", OPEN, DIR);
            if st != SUCCESS {
                break;
            }
            fids.push(fid);
        }
        let all = fids.len() == HANDLES;
        for f in fids {
            self.shut(f);
        }
        all
    }
}

fn handles() {
    let mut c = Client::ready();
    c.put_file("a.wav", b"a");
    let mut fids = Vec::new();
    for _ in 0..HANDLES {
        let (st, f) = c.open("a.wav", OPEN, 0);
        check!(st == SUCCESS);
        fids.push(f);
    }
    // no more: an error, not a panic, and nothing made
    check!(c.open("a.wav", OPEN, 0).0 == ACCESS_DENIED);
    check!(c.open("b.wav", MAKE, 0).0 != SUCCESS);
    c.connect("\\\\x\\IPC$");
    check!(c.open("srvsvc", OPEN, 0).0 == ACCESS_DENIED);
    c.connect("\\\\x\\CARD");
    // one closed, one free; an old handle's number doesn't open the new one
    let old = fids[3];
    c.shut(old);
    let (st, f) = c.open("a.wav", OPEN, 0);
    check!(st == SUCCESS && f != old);
    check!(status(&c.call(READ, &read(old, 0, 1))) == FILE_CLOSED);
    fids[3] = f;
    // handles that were never given
    let mut bogus = [0u8; 16];
    bogus[0] = 200;
    check!(status(&c.call(READ, &read(bogus, 0, 1))) == FILE_CLOSED);
    check!(status(&c.call(READ, &read([0; 16], 0, 1))) == FILE_CLOSED);
    check!(status(&c.call(READ, &read(CHAINED, 0, 1))) == FILE_CLOSED);
    // LOGOFF closes them all; a new session starts with none
    c.call(LOGOFF, &body(4, 4, &[]));
    let r = c.call(SESSION_SETUP, &session_setup(&spnego(&ntlm_negotiate())));
    c.session = rd64(&r, 40);
    c.call(SESSION_SETUP, &session_setup(&spnego_resp(&ntlm_auth())));
    check!(c.server_handles_free());
    // reset (a new connection): nothing open, signed out
    c.open("a.wav", OPEN, 0);
    c.server.reset();
    check!(status(&c.connect("\\\\x\\CARD")) == USER_SESSION_DELETED);
}

/// Every message the other tests' sessions sent, cut at every length, to a server signed in and connected: nothing
/// panics, and no answer is longer than the room it had.
fn cut_short() {
    let mut all = Vec::new();
    for t in [session as fn() -> Client, files_client, shares_client] {
        all.extend(t().sent);
    }
    let mut c = Client::ready();
    c.put_file("a.wav", &pattern(3000, 4));
    let mut out = vec![0u8; OUT];
    let mut cuts = 0;
    for m in &all {
        for n in 0..m.len().min(4096) {
            let r = c.server.message(&mut c.fs, &m[..n], &mut out);
            check!(r <= OUT);
            cuts += 1;
        }
    }
    check!(cuts > 10_000);
}

fn files_client() -> Client {
    let mut c = Client::ready();
    c.open("d", MAKE, DIR);
    c.put_file("d\\a.wav", &pattern(MAX_IO as usize + 10, 5));
    let (_, f) = c.open("d\\a.wav", OPEN, 0);
    c.call(READ, &read(f, 0, MAX_IO));
    c.call(QUERY_INFO, &query_info(f, 1, 18, 4096));
    c.call(SET_INFO, &set_info(f, 1, 10, &rename_to("d\\b.wav", true)));
    c.call(SET_INFO, &set_info(f, 1, 20, &3u64.to_le_bytes()));
    c.call(SET_INFO, &set_info(f, 1, 13, &[1]));
    c.call(FLUSH, &flush(f));
    c.shut(f);
    let (_, d) = c.open("d", OPEN, DIR);
    c.call(QUERY_DIRECTORY, &query_directory(d, 37, 1, "*", 4096));
    c.call(QUERY_INFO, &query_info(d, 2, 1, 4096));
    c.shut(d);
    let m = chain(&[(CREATE, false, create("d", OPEN, DIR)), (QUERY_INFO, true, query_info(CHAINED, 1, 5, 24)),
        (CLOSE, true, close(CHAINED, 0))], 900, c.tree, c.session);
    c.raw(&m);
    c
}

fn shares_client() -> Client {
    let mut c = Client::ready();
    c.connect("\\\\x\\IPC$");
    let (_, p) = c.open("srvsvc", OPEN, 0);
    c.call(WRITE, &write(p, 0, &rpc_bind(true)));
    c.call(READ, &read(p, 0, 1024));
    c.call(IOCTL, &ioctl(p, 0x0011_C017, &rpc_call(15, 1), 4280));
    c.call(IOCTL, &ioctl(p, 0x0011_C017, &rpc_call(15, 0), 4280));
    c.call(QUERY_INFO, &query_info(p, 1, 5, 24));
    c.shut(p);
    c
}

fn main() {
    session();
    shares();
    files();
    folders();
    changes();
    compound();
    handles();
    cut_short();
    if FAILED.load(Ordering::Relaxed) {
        std::process::exit(1);
    }
    println!("share smb OK");
}
