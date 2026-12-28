// SPDX-License-Identifier: MPL-2.0
//! An SMB2 server (dialects 2.0.2 and 2.1), written from Microsoft's open specifications [MS-SMB2], [MS-FSCC],
//! [MS-NLMP] and [MS-SPNG]. One share, guest sessions only, no signing, no streams, no locks, no oplocks.
//!
//! [`Server::message`] takes one message (a compound chain included, without the 4-byte transport header) and
//! writes the answer. The files are behind [`Fs`]. Everything read from the network is bounds-checked: a short or
//! malformed request gets an error, never a panic.

#[cfg(feature = "trace")]
use core::fmt;

/// The most a READ or WRITE moves.
pub const MAX_IO: u32 = 16384;
/// The longest path, in UTF-8 bytes.
pub const PATH_MAX: usize = 256;
/// Open files and folders at once.
pub const HANDLES: usize = 16;

/// A file's or folder's facts. `time` is a FILETIME (100 ns since 1601), `id` a number unique on the volume.
#[derive(Clone, Copy, Default, Debug)]
pub struct Stat {
    pub dir: bool,
    pub size: u64,
    pub time: u64,
    pub id: u64,
}

/// An NTSTATUS.
pub type Status = u32;

#[allow(dead_code)] // (the full list, some not sent)
pub mod status {
    pub const SUCCESS: u32 = 0;
    pub const BUFFER_OVERFLOW: u32 = 0x8000_0005;
    pub const NO_MORE_FILES: u32 = 0x8000_0006;
    pub const NOT_IMPLEMENTED: u32 = 0xC000_0002;
    pub const INVALID_INFO_CLASS: u32 = 0xC000_0003;
    pub const INFO_LENGTH_MISMATCH: u32 = 0xC000_0004;
    pub const INVALID_PARAMETER: u32 = 0xC000_000D;
    pub const NO_SUCH_FILE: u32 = 0xC000_000F;
    pub const INVALID_DEVICE_REQUEST: u32 = 0xC000_0010;
    pub const END_OF_FILE: u32 = 0xC000_0011;
    pub const MORE_PROCESSING_REQUIRED: u32 = 0xC000_0016;
    pub const ACCESS_DENIED: u32 = 0xC000_0022;
    pub const OBJECT_NAME_INVALID: u32 = 0xC000_0033;
    pub const OBJECT_NAME_NOT_FOUND: u32 = 0xC000_0034;
    pub const OBJECT_NAME_COLLISION: u32 = 0xC000_0035;
    pub const OBJECT_PATH_NOT_FOUND: u32 = 0xC000_003A;
    pub const LOGON_FAILURE: u32 = 0xC000_006D;
    pub const DISK_FULL: u32 = 0xC000_007F;
    pub const FILE_IS_A_DIRECTORY: u32 = 0xC000_00BA;
    pub const NOT_SUPPORTED: u32 = 0xC000_00BB;
    pub const BAD_NETWORK_NAME: u32 = 0xC000_00CC;
    pub const DIRECTORY_NOT_EMPTY: u32 = 0xC000_0101;
    pub const NOT_A_DIRECTORY: u32 = 0xC000_0103;
    pub const FILE_CLOSED: u32 = 0xC000_0128;
    pub const FS_DRIVER_REQUIRED: u32 = 0xC000_019C;
    pub const USER_SESSION_DELETED: u32 = 0xC000_0203;
}
use status::*;

/// The files the share serves. Paths are UTF-8, `/` between names, no leading `/`; the share's root is "".
pub trait Fs {
    fn stat(&mut self, path: &str) -> Result<Stat, Status>;
    /// Calls `each` with the entries of folder `path`, from `*cursor` on, in a fixed order, moving the cursor past
    /// each one `each` takes (returns true). When `each` returns false, the listing stops there, and the next call
    /// gives that entry again. "." and ".." aren't entries.
    fn list(&mut self, path: &str, cursor: &mut u32, each: &mut dyn FnMut(&str, &Stat) -> bool)
        -> Result<(), Status>;
    /// Reads from `offset`: the bytes read, 0 at or past the end.
    fn read(&mut self, path: &str, offset: u64, to: &mut [u8]) -> Result<usize, Status>;
    /// Writes at `offset`, growing the file as needed.
    fn write(&mut self, path: &str, offset: u64, from: &[u8]) -> Result<(), Status>;
    /// Makes an empty file or folder; `path` must not exist.
    fn create(&mut self, path: &str, dir: bool) -> Result<(), Status>;
    fn truncate(&mut self, path: &str, size: u64) -> Result<(), Status>;
    /// Removes a file, or an empty folder.
    fn remove(&mut self, path: &str) -> Result<(), Status>;
    /// Moves or renames; `to` must not exist.
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Status>;
    /// The volume's size and free space, in bytes.
    fn space(&mut self) -> (u64, u64);
    /// What was written, made safe on the medium (a file closed, a FLUSH, a quiet moment).
    fn flush(&mut self) {}
}

// --- bytes ------------------------------------------------------------------------------------------------------

#[inline(never)]
fn rd16(b: &[u8], o: usize) -> u16 {
    match b.get(o..o + 2) { Some(s) => u16::from_le_bytes([s[0], s[1]]), None => 0 }
}
#[inline(never)]
fn rd32(b: &[u8], o: usize) -> u32 {
    match b.get(o..o + 4) { Some(s) => u32::from_le_bytes([s[0], s[1], s[2], s[3]]), None => 0 }
}
#[inline(never)]
fn rd64(b: &[u8], o: usize) -> u64 {
    rd32(b, o) as u64 | (rd32(b, o + 4) as u64) << 32
}
#[inline(never)]
fn wr16(b: &mut [u8], o: usize, v: u16) {
    if let Some(s) = b.get_mut(o..o + 2) { s.copy_from_slice(&v.to_le_bytes()) }
}
#[inline(never)]
fn wr32(b: &mut [u8], o: usize, v: u32) {
    if let Some(s) = b.get_mut(o..o + 4) { s.copy_from_slice(&v.to_le_bytes()) }
}
#[inline(never)]
fn wr64(b: &mut [u8], o: usize, v: u64) {
    if let Some(s) = b.get_mut(o..o + 8) { s.copy_from_slice(&v.to_le_bytes()) }
}
fn put(b: &mut [u8], o: usize, v: &[u8]) -> bool {
    match b.get_mut(o..o + v.len()) { Some(s) => { s.copy_from_slice(v); true } None => false }
}
/// n zeros at o, as many as fit.
fn zero(b: &mut [u8], o: usize, n: usize) {
    let end = (o + n).min(b.len());
    if let Some(s) = b.get_mut(o..end) { s.fill(0) }
}
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}
fn align8(n: usize) -> usize {
    (n + 7) & !7
}

/// `s` as UTF-16LE at `o`: the bytes written, or None if it doesn't fit.
fn put_utf16(b: &mut [u8], o: usize, s: &str) -> Option<usize> {
    let mut n = 0;
    for u in s.encode_utf16() {
        if o + n + 2 > b.len() { return None }
        wr16(b, o + n, u);
        n += 2;
    }
    Some(n)
}
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count() * 2
}

/// A path from the wire (UTF-16LE, `\` between names) into `to`: its length, or why it can't be.
fn path_from(name: &[u8], to: &mut [u8; PATH_MAX]) -> Result<usize, Status> {
    let units = name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
    let mut n = 0;
    for c in char::decode_utf16(units) {
        let c = c.map_err(|_| OBJECT_NAME_INVALID)?;
        let c = if c == '\\' { '/' } else { c };
        if c == ':' { return Err(OBJECT_NAME_NOT_FOUND) } // a named stream: none here
        if c == '\0' || c == '*' || c == '?' || c == '"' || c == '<' || c == '>' || c == '|' {
            return Err(OBJECT_NAME_INVALID);
        }
        if c == '/' && n == 0 { continue }
        let mut tmp = [0u8; 4];
        let e = c.encode_utf8(&mut tmp).as_bytes();
        if n + e.len() > PATH_MAX { return Err(OBJECT_NAME_INVALID) }
        to[n..n + e.len()].copy_from_slice(e);
        n += e.len();
    }
    while n > 0 && to[n - 1] == b'/' { n -= 1 }
    let p = core::str::from_utf8(&to[..n]).map_err(|_| OBJECT_NAME_INVALID)?;
    if p.split('/').any(|c| c.is_empty() || c == "." || c == "..") && n > 0 { return Err(OBJECT_NAME_INVALID) }
    Ok(n)
}

/// A DOS wildcard match, `*` and `?`, ignoring ASCII case.
fn matches(pat: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n, mut star, mut back) = (0, 0, usize::MAX, 0);
    while n < name.len() {
        if p < pat.len() && (pat[p] == b'?' || pat[p].eq_ignore_ascii_case(&name[n])) {
            p += 1;
            n += 1;
        } else if p < pat.len() && pat[p] == b'*' {
            star = p;
            p += 1;
            back = n;
        } else if star != usize::MAX {
            p = star + 1;
            back += 1;
            n = back;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == b'*' { p += 1 }
    p == pat.len()
}

fn parent(path: &str) -> &str {
    match path.rfind('/') { Some(i) => &path[..i], None => "" }
}
fn leaf(path: &str) -> &str {
    match path.rfind('/') { Some(i) => &path[i + 1..], None => path }
}

// --- the server -------------------------------------------------------------------------------------------------

const HDR: usize = 64;
const FLAG_RESPONSE: u32 = 0x1;
const FLAG_RELATED: u32 = 0x4;

const NEGOTIATE: u16 = 0;
const SESSION_SETUP: u16 = 1;
const LOGOFF: u16 = 2;
const TREE_CONNECT: u16 = 3;
const TREE_DISCONNECT: u16 = 4;
const CREATE: u16 = 5;
const CLOSE: u16 = 6;
const FLUSH: u16 = 7;
const READ: u16 = 8;
const WRITE: u16 = 9;
const LOCK: u16 = 10;
const IOCTL: u16 = 11;
const CANCEL: u16 = 12;
const ECHO: u16 = 13;
const QUERY_DIRECTORY: u16 = 14;
const CHANGE_NOTIFY: u16 = 15;
const QUERY_INFO: u16 = 16;
const SET_INFO: u16 = 17;

const ATTR_HIDDEN: u32 = 0x2;
const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_ARCHIVE: u32 = 0x20;

const TREE_DISK: u32 = 1;
const TREE_IPC: u32 = 2;

/// SPNEGO's NegTokenInit, offering NTLMSSP only.
const NEG_TOKEN_INIT: [u8; 30] = [
    0x60, 0x1c, 0x06, 0x06, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x02, 0xa0, 0x12, 0x30, 0x10, 0xa0, 0x0e, 0x30, 0x0c, 0x06,
    0x0a, 0x2b, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x02, 0x0a,
];
const NTLMSSP_OID: [u8; 12] = [0x06, 0x0a, 0x2b, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x02, 0x0a];
/// NegTokenResp, accept-completed.
const NEG_TOKEN_DONE: [u8; 9] = [0xa1, 0x07, 0x30, 0x05, 0xa0, 0x03, 0x0a, 0x01, 0x00];

#[derive(Clone, Copy)]
struct Handle {
    used: bool,
    num: u32,
    tree: u32,
    path: [u8; PATH_MAX],
    len: usize,
    dir: bool,
    delete: bool,
    cursor: u32,
    dots: u8,
    started: bool,
    done: bool,
}

const FREE: Handle = Handle {
    used: false, num: 0, tree: 0, path: [0; PATH_MAX], len: 0, dir: false, delete: false, cursor: 0, dots: 0,
    started: false, done: false,
};

impl Handle {
    fn path(&self) -> &str {
        core::str::from_utf8(&self.path[..self.len]).unwrap_or("")
    }
}

/// What a compound chain carries from one request to the next.
struct Chain {
    fid: Option<usize>,
    status: Status,
    session: u64,
    tree: u32,
}

/// The share's name, and the volume's label.
const SHARE: &str = "CARD";

pub struct Server {
    handles: [Handle; HANDLES],
    num: u32,
    session: u64,
    authed: bool,
    dialect: u16,
    /// The time now, as a FILETIME: the host sets it.
    pub now: u64,
    /// The srvsvc pipe's answer waiting to be read (a WRITE of a call, then a READ).
    pipe_out: [u8; PIPE_MAX],
    pipe_len: usize,
    /// Each request and its answer, for a log.
    #[cfg(feature = "trace")]
    pub trace: Option<fn(fmt::Arguments)>,
}

/// A log of the requests, with the feature "trace" (a computer's build): none on the FM-1, which has no core::fmt.
macro_rules! trace {
    ($s:expr, $($a:tt)*) => {
        #[cfg(feature = "trace")]
        if let Some(t) = $s.trace { t(format_args!($($a)*)) }
    };
}

impl Server {
    /// Back to a fresh server, in place (a new connection): what it had open forgotten.
    pub fn reset(&mut self) {
        for h in &mut self.handles {
            h.used = false;
        }
        self.session = 0;
        self.authed = false;
        self.dialect = 0;
        self.pipe_len = 0;
    }

    /// All zeros: a static of it takes no room in the app's file.
    pub const fn new() -> Server {
        Server {
            handles: [FREE; HANDLES], num: 0, session: 0, authed: false, dialect: 0, now: 0,
            pipe_out: [0; PIPE_MAX], pipe_len: 0,
            #[cfg(feature = "trace")]
            trace: None,
        }
    }

    /// One message in, its answer out: the answer's length, 0 for none.
    pub fn message<F: Fs>(&mut self, fs: &mut F, req: &[u8], out: &mut [u8]) -> usize {
        if req.len() >= 5 && req[0..4] == *b"\xffSMB" && req[4] == 0x72 {
            return self.smb1_negotiate(req, out);
        }
        let mut chain = Chain { fid: None, status: SUCCESS, session: 0, tree: 0 };
        let (mut off, mut o, mut prev) = (0usize, 0usize, None::<usize>);
        loop {
            let Some(msg) = req.get(off..) else { break };
            if msg.len() < HDR || msg[0..4] != *b"\xfeSMB" { break }
            let next = rd32(msg, 20) as usize;
            let msg = if next != 0 { msg.get(..next).unwrap_or(msg) } else { msg };
            // (a NextCommand that cuts the message inside its header: no message)
            if msg.len() < HDR { break }
            if let Some(p) = prev {
                o = align8(o);
                if o > out.len() { break }
                wr32(out, p + 20, (o - p) as u32);
            }
            let n = self.request(fs, msg, &mut out[o..], &mut chain);
            if n == 0 { break }
            prev = Some(o);
            o += n;
            if next == 0 || next < HDR { break }
            off += next;
        }
        o
    }

    /// One request of a chain: the answer's length.
    fn request<F: Fs>(&mut self, fs: &mut F, msg: &[u8], out: &mut [u8], chain: &mut Chain) -> usize {
        if out.len() < HDR + 16 { return 0 }
        let cmd = rd16(msg, 12);
        let flags = rd32(msg, 16);
        let related = flags & FLAG_RELATED != 0;
        if cmd == CANCEL { return 0 }
        out[..HDR].copy_from_slice(&msg[..HDR]);
        wr16(out, 6, 0);
        wr32(out, 16, FLAG_RESPONSE | (flags & FLAG_RELATED));
        wr32(out, 20, 0);
        wr16(out, 14, rd16(msg, 14).clamp(1, 64));
        out[48..64].fill(0);
        if related {
            if rd64(msg, 40) == u64::MAX { wr64(out, 40, chain.session) }
            if rd32(msg, 36) == u32::MAX { wr32(out, 36, chain.tree) }
        }
        chain.session = rd64(out, 40);
        chain.tree = rd32(out, 36);

        let (st, n) = if related && chain.status != SUCCESS && cmd != CLOSE {
            (chain.status, 0)
        } else if cmd > NEGOTIATE && cmd != SESSION_SETUP && cmd != ECHO && (!self.authed || chain.session != self.session) {
            (USER_SESSION_DELETED, 0)
        } else {
            match cmd {
                NEGOTIATE => self.negotiate(msg, out),
                SESSION_SETUP => self.session_setup(msg, out),
                LOGOFF => { self.authed = false; self.close_all(fs); (SUCCESS, small(out, 4)) }
                TREE_CONNECT => self.tree_connect(msg, out),
                TREE_DISCONNECT => (SUCCESS, small(out, 4)),
                CREATE => self.create(fs, msg, out, chain),
                CLOSE => self.close(fs, msg, out, chain),
                FLUSH => { fs.flush(); (SUCCESS, small(out, 4)) }
                LOCK | ECHO => (SUCCESS, small(out, 4)),
                READ => self.read(fs, msg, out, chain),
                WRITE => self.write(fs, msg, out, chain),
                IOCTL => self.ioctl(msg, out, chain),
                QUERY_DIRECTORY => self.query_directory(fs, msg, out, chain),
                CHANGE_NOTIFY => (NOT_SUPPORTED, 0),
                QUERY_INFO => self.query_info(fs, msg, out, chain),
                SET_INFO => self.set_info(fs, msg, out, chain),
                _ => (NOT_SUPPORTED, 0),
            }
        };
        if cmd == CREATE { chain.status = st }
        wr32(out, 8, st);
        let n = if st & 0xC000_0000 == 0xC000_0000 && n == 0 || n == 0 {
            // an error's body: StructureSize 9, no error data
            out[HDR..HDR + 9].fill(0);
            wr16(out, HDR, 9);
            9
        } else {
            n
        };
        trace!(self, "  {} -> {:08x}", name(cmd), st);
        // An answer longer than the room left (late in a compound chain): none, and the chain ends there.
        if HDR + n > out.len() { return 0 }
        HDR + n
    }

    fn smb1_negotiate(&mut self, req: &[u8], out: &mut [u8]) -> usize {
        let dialect = if find(req, b"SMB 2.???").is_some() {
            0x02ff
        } else if find(req, b"SMB 2.002").is_some() {
            0x0202
        } else {
            return 0;
        };
        if out.len() < HDR + 64 + NEG_TOKEN_INIT.len() { return 0 }
        trace!(self, "SMB1 NEGOTIATE -> {:04x}", dialect);
        out[..HDR].fill(0);
        put(out, 0, b"\xfeSMB");
        wr16(out, 4, 64);
        wr16(out, 14, 1);
        wr32(out, 16, FLAG_RESPONSE);
        HDR + self.negotiate_body(dialect, out)
    }

    fn negotiate(&mut self, msg: &[u8], out: &mut [u8]) -> (Status, usize) {
        let count = rd16(msg, HDR + 2) as usize;
        let mut best = 0u16;
        for i in 0..count.min(32) {
            let d = rd16(msg, HDR + 36 + 2 * i);
            if (d == 0x0202 || d == 0x0210) && d > best { best = d }
        }
        trace!(self, "NEGOTIATE ({} dialects) -> {:04x}", count, best);
        if best == 0 { return (NOT_SUPPORTED, 0) }
        (SUCCESS, self.negotiate_body(best, out))
    }

    fn negotiate_body(&mut self, dialect: u16, out: &mut [u8]) -> usize {
        self.dialect = dialect;
        let b = HDR;
        zero(out, b, 64);
        wr16(out, b, 65);
        wr16(out, b + 2, 0x1); // signing enabled, not required
        wr16(out, b + 4, dialect);
        put(out, b + 8, b"FM-1 card share!"); // server GUID
        wr32(out, b + 24, 0); // no large MTU: one credit a request
        wr32(out, b + 28, MAX_IO);
        wr32(out, b + 32, MAX_IO);
        wr32(out, b + 36, MAX_IO);
        wr64(out, b + 40, self.now);
        wr16(out, b + 56, (HDR + 64) as u16);
        wr16(out, b + 58, NEG_TOKEN_INIT.len() as u16);
        put(out, b + 64, &NEG_TOKEN_INIT);
        64 + NEG_TOKEN_INIT.len()
    }

    fn session_setup(&mut self, msg: &[u8], out: &mut [u8]) -> (Status, usize) {
        let so = rd16(msg, HDR + 12) as usize;
        let sl = rd16(msg, HDR + 14) as usize;
        let blob = msg.get(so..so + sl).unwrap_or(&[]);
        let spnego = matches!(blob.first(), Some(0x60) | Some(0xa1));
        let at = find(blob, b"NTLMSSP\0");
        let kind = at.map(|i| rd32(blob, i + 8)).unwrap_or(0);
        let b = HDR;
        zero(out, b, 8);
        wr16(out, b, 9);
        wr16(out, b + 4, (HDR + 8) as u16);
        match (kind, at) {
            (1, Some(i)) => {
                self.num = self.num.wrapping_add(1);
                self.session = 0x0000_0400_0000_0000 + self.num as u64;
                self.authed = false;
                wr64(out, 40, self.session);
                let client_flags = rd32(blob, i + 12);
                let mut tok = [0u8; 200];
                let tn = self.challenge(client_flags, &mut tok);
                let n = if spnego { wrap_challenge(&tok[..tn], &mut out[b + 8..]) } else {
                    put(out, b + 8, &tok[..tn]);
                    tn
                };
                wr16(out, b + 6, n as u16);
                trace!(self, "SESSION_SETUP negotiate (flags {:08x}, spnego {})", client_flags, spnego);
                (MORE_PROCESSING_REQUIRED, 8 + n)
            }
            (3, Some(i)) => {
                let user_len = rd16(blob, i + 36) as usize;
                let user_off = rd32(blob, i + 40) as usize;
                let user = blob.get(i + user_off..i + user_off + user_len).unwrap_or(&[]);
                let _ = user;
                trace!(self, "SESSION_SETUP authenticate (user {} bytes) -> guest", user.len());
                self.authed = true;
                self.session = rd64(msg, 40);
                wr16(out, b + 2, 0x1); // a guest
                let n = if spnego { put(out, b + 8, &NEG_TOKEN_DONE); NEG_TOKEN_DONE.len() } else { 0 };
                wr16(out, b + 6, n as u16);
                if n == 0 { wr16(out, b + 4, 0) }
                (SUCCESS, 8 + n.max(1))
            }
            _ => {
                trace!(self, "SESSION_SETUP: no NTLMSSP ({} bytes)", blob.len());
                (LOGON_FAILURE, 0)
            }
        }
    }

    /// An NTLMSSP CHALLENGE: its length.
    fn challenge(&self, client_flags: u32, t: &mut [u8]) -> usize {
        let want = 0x1 | 0x10 | 0x200 | 0x8000 | 0x80000 | 0x2000_0000 | 0x4000_0000 | 0x8000_0000;
        let flags = (client_flags & want) | 0x1 | 0x4 | 0x2_0000 | 0x80_0000 | 0x200_0000;
        put(t, 0, b"NTLMSSP\0");
        wr32(t, 8, 2);
        let name = "FM1";
        let nl = utf16_len(name);
        wr16(t, 12, nl as u16);
        wr16(t, 14, nl as u16);
        wr32(t, 16, 56);
        put_utf16(t, 56, name);
        wr32(t, 20, flags);
        put(t, 24, &(self.now ^ 0x5a5a_1234_9876_fedc).to_le_bytes()); // the challenge: never checked
        let mut p = 56 + nl;
        let info = p;
        for (kind, v) in [(2u16, "FM1"), (1, "FM1"), (4, "local"), (3, "fm1.local")] {
            let l = utf16_len(v);
            wr16(t, p, kind);
            wr16(t, p + 2, l as u16);
            put_utf16(t, p + 4, v);
            p += 4 + l;
        }
        wr16(t, p, 7);
        wr16(t, p + 2, 8);
        wr64(t, p + 4, self.now);
        p += 12;
        wr32(t, p, 0);
        p += 4;
        wr16(t, 40, (p - info) as u16);
        wr16(t, 42, (p - info) as u16);
        wr32(t, 44, info as u32);
        put(t, 48, &[6, 1, 0xb1, 0x1d, 0, 0, 0, 15]);
        p
    }

    fn tree_connect(&mut self, msg: &[u8], out: &mut [u8]) -> (Status, usize) {
        let po = rd16(msg, HDR + 4) as usize;
        let pl = rd16(msg, HDR + 6) as usize;
        let raw = msg.get(po..po + pl).unwrap_or(&[]);
        let mut p = [0u8; PATH_MAX];
        let n = path_from(raw, &mut p).unwrap_or(0);
        let path = core::str::from_utf8(&p[..n]).unwrap_or("");
        let share = leaf(path);
        let ipc = share.eq_ignore_ascii_case("IPC$");
        trace!(self, "TREE_CONNECT {}", path);
        if !ipc && !share.eq_ignore_ascii_case(SHARE) { return (BAD_NETWORK_NAME, 0) }
        let tree = if ipc { TREE_IPC } else { TREE_DISK };
        wr32(out, 36, tree);
        let b = HDR;
        zero(out, b, 16);
        wr16(out, b, 16);
        out[b + 2] = if ipc { 2 } else { 1 };
        wr32(out, b + 12, 0x001f_01ff);
        (SUCCESS, 16)
    }

    fn ioctl(&mut self, msg: &[u8], out: &mut [u8], chain: &mut Chain) -> (Status, usize) {
        let code = rd32(msg, HDR + 4);
        trace!(self, "IOCTL {:08x}", code);
        match code {
            0x0006_0194 => (FS_DRIVER_REQUIRED, 0), // DFS referrals: not a DFS server
            0x0011_C017 => {
                // FSCTL_PIPE_TRANSCEIVE: an RPC call on srvsvc in, its answer out
                let Some(i) = self.handle(msg, HDR + 8, chain) else { return (FILE_CLOSED, 0) };
                if self.handles[i].tree != TREE_IPC { return (INVALID_DEVICE_REQUEST, 0) }
                let io = rd32(msg, HDR + 24) as usize;
                let ic = rd32(msg, HDR + 28) as usize;
                let Some(input) = msg.get(io..io + ic) else { return (INVALID_PARAMETER, 0) };
                let b = HDR;
                let room = out.len().saturating_sub(b + 48).min(rd32(msg, HDR + 44) as usize).min(PIPE_MAX);
                let mut ans = [0u8; PIPE_MAX];
                let n = rpc(input, &mut ans).min(room);
                zero(out, b, 48);
                wr16(out, b, 49);
                wr32(out, b + 4, code);
                put(out, b + 8, &msg[HDR + 8..HDR + 24]);
                wr32(out, b + 24, (HDR + 48) as u32);
                wr32(out, b + 32, (HDR + 48) as u32);
                wr32(out, b + 36, n as u32);
                put(out, b + 48, &ans[..n]);
                (SUCCESS, 48 + n.max(1))
            }
            _ => (NOT_SUPPORTED, 0),
        }
    }

    /// The handle a request names: its index.
    fn handle(&self, msg: &[u8], at: usize, chain: &Chain) -> Option<usize> {
        let p = rd64(msg, at);
        let v = rd64(msg, at + 8);
        if p == u64::MAX && v == u64::MAX { return chain.fid }
        let i = p.checked_sub(1)? as usize;
        let h = self.handles.get(i)?;
        (h.used && h.num as u64 == v).then_some(i)
    }

    fn close_all<F: Fs>(&mut self, fs: &mut F) {
        for i in 0..HANDLES {
            if self.handles[i].used { self.release(fs, i) }
        }
    }

    fn release<F: Fs>(&mut self, fs: &mut F, i: usize) {
        let h = self.handles[i];
        self.handles[i].used = false;
        if h.delete {
            let _r = fs.remove(h.path());
            trace!(self, "    delete {} -> {:?}", h.path(), _r);
        }
    }

    fn create<F: Fs>(&mut self, fs: &mut F, msg: &[u8], out: &mut [u8], chain: &mut Chain) -> (Status, usize) {
        let b = HDR;
        let disposition = rd32(msg, b + 36);
        let options = rd32(msg, b + 40);
        let no = rd16(msg, b + 44) as usize;
        let nl = rd16(msg, b + 46) as usize;
        let mut path = [0u8; PATH_MAX];
        let n = match path_from(msg.get(no..no + nl).unwrap_or(&[]), &mut path) {
            Ok(n) => n,
            Err(e) => {
                trace!(self, "CREATE (bad name) -> {:08x}", e);
                return (e, 0);
            }
        };
        let p = core::str::from_utf8(&path[..n]).unwrap_or("");
        trace!(self, "CREATE '{}' disp {} opts {:x}", p, disposition, options);
        if rd32(msg, 36) == TREE_IPC {
            // IPC$: the srvsvc pipe alone (the shares' list), no other
            if !p.eq_ignore_ascii_case("srvsvc") { return (OBJECT_NAME_NOT_FOUND, 0) }
            let Some(i) = self.handles.iter().position(|h| !h.used) else { return (ACCESS_DENIED, 0) };
            self.num = self.num.wrapping_add(1);
            self.handles[i] = Handle { used: true, num: self.num, tree: TREE_IPC, path, len: n, ..FREE };
            self.pipe_len = 0;
            chain.fid = Some(i);
            zero(out, b, 89);
            wr16(out, b, 89);
            wr32(out, b + 4, 1);
            wr32(out, b + 56, 0x80); // FILE_ATTRIBUTE_NORMAL
            wr64(out, b + 64, i as u64 + 1);
            wr64(out, b + 72, self.num as u64);
            return (SUCCESS, 89);
        }
        let want_dir = options & 0x1 != 0;
        let not_dir = options & 0x40 != 0;
        let existing = fs.stat(p);
        let action;
        match existing {
            Ok(st) => {
                if st.dir && not_dir { return (FILE_IS_A_DIRECTORY, 0) }
                if !st.dir && want_dir { return (NOT_A_DIRECTORY, 0) }
                match disposition {
                    2 => return (OBJECT_NAME_COLLISION, 0),
                    1 | 3 => action = 1,
                    0 | 4 | 5 => {
                        if st.dir { return (FILE_IS_A_DIRECTORY, 0) }
                        if let Err(e) = fs.truncate(p, 0) { return (e, 0) }
                        action = if disposition == 0 { 0 } else { 3 };
                    }
                    _ => return (INVALID_PARAMETER, 0),
                }
            }
            Err(_) => match disposition {
                1 | 4 => {
                    let parent_ok = fs.stat(parent(p)).map(|s| s.dir).unwrap_or(false);
                    return (if parent_ok { OBJECT_NAME_NOT_FOUND } else { OBJECT_PATH_NOT_FOUND }, 0);
                }
                0 | 2 | 3 | 5 => {
                    if n == 0 { return (ACCESS_DENIED, 0) }
                    if let Err(e) = fs.create(p, want_dir) { return (e, 0) }
                    action = 2;
                }
                _ => return (INVALID_PARAMETER, 0),
            },
        }
        let st = match fs.stat(p) { Ok(s) => s, Err(e) => return (e, 0) };
        let Some(i) = self.handles.iter().position(|h| !h.used) else { return (ACCESS_DENIED, 0) };
        self.num = self.num.wrapping_add(1);
        self.handles[i] = Handle {
            used: true, num: self.num, tree: rd32(msg, 36), path, len: n, dir: st.dir,
            delete: options & 0x1000 != 0, cursor: 0, dots: 0, started: false, done: false,
        };
        chain.fid = Some(i);
        zero(out, b, 89);
        wr16(out, b, 89);
        wr32(out, b + 4, action);
        self.times(out, b + 8, &st);
        wr64(out, b + 40, alloc(st.size));
        wr64(out, b + 48, st.size);
        wr32(out, b + 56, attrs(p, &st));
        wr64(out, b + 64, i as u64 + 1);
        wr64(out, b + 72, self.num as u64);
        (SUCCESS, 89)
    }

    fn times(&self, out: &mut [u8], at: usize, st: &Stat) {
        let t = if st.time != 0 { st.time } else { self.now };
        for k in 0..4 { wr64(out, at + 8 * k, t) }
    }

    fn close<F: Fs>(&mut self, fs: &mut F, msg: &[u8], out: &mut [u8], chain: &mut Chain) -> (Status, usize) {
        let Some(i) = self.handle(msg, HDR + 8, chain) else { return (FILE_CLOSED, 0) };
        let flags = rd16(msg, HDR + 2);
        let b = HDR;
        zero(out, b, 60);
        wr16(out, b, 60);
        if flags & 1 != 0 {
            let h = self.handles[i];
            if let Ok(st) = fs.stat(h.path()) {
                wr16(out, b + 2, 1);
                self.times(out, b + 8, &st);
                wr64(out, b + 40, alloc(st.size));
                wr64(out, b + 48, st.size);
                wr32(out, b + 56, attrs(h.path(), &st));
            }
        }
        trace!(self, "CLOSE '{}'", self.handles[i].path());
        self.release(fs, i);
        fs.flush();
        (SUCCESS, 60)
    }

    fn read<F: Fs>(&mut self, fs: &mut F, msg: &[u8], out: &mut [u8], chain: &mut Chain) -> (Status, usize) {
        let Some(i) = self.handle(msg, HDR + 16, chain) else { return (FILE_CLOSED, 0) };
        let h = self.handles[i];
        if h.dir { return (INVALID_DEVICE_REQUEST, 0) }
        if h.tree == TREE_IPC {
            // the answer to the call written
            let want = rd32(msg, HDR + 4) as usize;
            let n = self.pipe_len.min(want).min(out.len().saturating_sub(HDR + 16));
            if self.pipe_len == 0 { return (END_OF_FILE, 0) }
            let b = HDR;
            zero(out, b, 16);
            wr16(out, b, 17);
            out[b + 2] = (HDR + 16) as u8;
            wr32(out, b + 4, n as u32);
            put(out, b + 16, &self.pipe_out[..n]);
            self.pipe_out.copy_within(n..self.pipe_len, 0);
            self.pipe_len -= n;
            return (if self.pipe_len != 0 { BUFFER_OVERFLOW } else { SUCCESS }, 16 + n);
        }
        let len = (rd32(msg, HDR + 4).min(MAX_IO) as usize).min(out.len().saturating_sub(HDR + 16));
        let offset = rd64(msg, HDR + 8);
        let b = HDR;
        let got = match fs.read(h.path(), offset, &mut out[b + 16..b + 16 + len]) { Ok(n) => n, Err(e) => return (e, 0) };
        trace!(self, "READ '{}' {}+{} -> {}", h.path(), offset, len, got);
        if got == 0 && len > 0 { return (END_OF_FILE, 0) }
        zero(out, b, 16);
        wr16(out, b, 17);
        out[b + 2] = (HDR + 16) as u8;
        wr32(out, b + 4, got as u32);
        (SUCCESS, 16 + got)
    }

    fn write<F: Fs>(&mut self, fs: &mut F, msg: &[u8], out: &mut [u8], chain: &mut Chain) -> (Status, usize) {
        let Some(i) = self.handle(msg, HDR + 16, chain) else { return (FILE_CLOSED, 0) };
        let h = self.handles[i];
        if h.dir { return (INVALID_DEVICE_REQUEST, 0) }
        let off = rd16(msg, HDR + 2) as usize;
        let len = rd32(msg, HDR + 4) as usize;
        let Some(data) = msg.get(off..off + len) else { return (INVALID_PARAMETER, 0) };
        let offset = rd64(msg, HDR + 8);
        trace!(self, "WRITE '{}' {}+{}", h.path(), offset, len);
        if h.tree == TREE_IPC {
            let mut ans = [0u8; PIPE_MAX];
            self.pipe_len = rpc(data, &mut ans);
            self.pipe_out = ans;
        } else if let Err(e) = fs.write(h.path(), offset, data) {
            return (e, 0);
        }
        let b = HDR;
        zero(out, b, 17);
        wr16(out, b, 17);
        wr32(out, b + 4, len as u32);
        (SUCCESS, 17)
    }

    fn query_directory<F: Fs>(&mut self, fs: &mut F, msg: &[u8], out: &mut [u8], chain: &mut Chain)
        -> (Status, usize) {
        let b = HDR;
        let class = msg.get(b + 2).copied().unwrap_or(0);
        let flags = msg.get(b + 3).copied().unwrap_or(0);
        let Some(i) = self.handle(msg, b + 8, chain) else { return (FILE_CLOSED, 0) };
        let no = rd16(msg, b + 24) as usize;
        let nl = rd16(msg, b + 26) as usize;
        let max = rd32(msg, b + 28) as usize;
        if !self.handles[i].dir { return (INVALID_PARAMETER, 0) }
        if !matches!(class, 1 | 2 | 3 | 12 | 37 | 38) { return (INVALID_INFO_CLASS, 0) }
        let mut pat = [0u8; PATH_MAX];
        let pn = {
            let raw = msg.get(no..no + nl).unwrap_or(&[]);
            let mut k = 0;
            for c in char::decode_utf16(raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]))) {
                let mut tmp = [0u8; 4];
                let e = c.unwrap_or('?').encode_utf8(&mut tmp).as_bytes();
                if k + e.len() > PATH_MAX { break }
                pat[k..k + e.len()].copy_from_slice(e);
                k += e.len();
            }
            k
        };
        let pat: &[u8] = if pn == 0 { b"*" } else { &pat[..pn] };
        let all = pat == b"*";
        if flags & (0x01 | 0x10) != 0 {
            let h = &mut self.handles[i];
            h.cursor = 0;
            h.dots = 0;
            h.started = false;
            h.done = false;
        }
        let h = self.handles[i];
        trace!(self, "QUERY_DIRECTORY '{}' class {} pattern '{}' flags {:x}", h.path(),
            class, core::str::from_utf8(pat).unwrap_or("?"), flags);
        if h.done { return (if h.started { NO_MORE_FILES } else { NO_SUCH_FILE }, 0) }
        let single = flags & 0x02 != 0;
        let limit = max.min(out.len().saturating_sub(b + 8));
        let buf = &mut out[b + 8..b + 8 + limit];
        let mut w = Writer { buf, pos: 0, last: None, count: 0, single, class };
        let mut dots = h.dots;
        if all {
            let here = fs.stat(h.path()).unwrap_or(Stat { dir: true, ..Stat::default() });
            while dots < 2 {
                if !w.entry(if dots == 0 { "." } else { ".." }, &here, self.now) { break }
                dots += 1;
            }
        }
        let mut cursor = h.cursor;
        let mut stopped = dots < 2 && all;
        if !stopped {
            let now = self.now;
            let r = fs.list(h.path(), &mut cursor, &mut |name, st| {
                if !matches(pat, name.as_bytes()) { return true }
                if w.entry(name, st, now) { true } else { stopped = true; false }
            });
            if let Err(e) = r { return (e, 0) }
        }
        let (count, used) = (w.count, w.pos);
        let hm = &mut self.handles[i];
        hm.cursor = cursor;
        hm.dots = dots;
        let was_started = hm.started;
        hm.started = true;
        if !stopped { hm.done = true }
        trace!(self, "    {} entries, {} bytes", count, used);
        if count == 0 {
            if stopped { return (BUFFER_OVERFLOW_SMALL, 0) }
            return (if was_started { NO_MORE_FILES } else { NO_SUCH_FILE }, 0);
        }
        zero(out, b, 8);
        wr16(out, b, 9);
        wr16(out, b + 2, (HDR + 8) as u16);
        wr32(out, b + 4, used as u32);
        (SUCCESS, 8 + used)
    }

    fn query_info<F: Fs>(&mut self, fs: &mut F, msg: &[u8], out: &mut [u8], chain: &mut Chain) -> (Status, usize) {
        let b = HDR;
        let kind = msg.get(b + 2).copied().unwrap_or(0);
        let class = msg.get(b + 3).copied().unwrap_or(0);
        let max = rd32(msg, b + 4) as usize;
        let Some(i) = self.handle(msg, b + 24, chain) else { return (FILE_CLOSED, 0) };
        let h = self.handles[i];
        if h.tree == TREE_IPC {
            if (kind, class) != (1, 5) { return (NOT_SUPPORTED, 0) }
            zero(out, b, 8 + 24); // FileStandardInformation: a pipe, nothing in it
            wr16(out, b, 9);
            wr16(out, b + 2, (HDR + 8) as u16);
            wr32(out, b + 4, 24);
            wr32(out, b + 8 + 16, 1);
            return (SUCCESS, 8 + 24);
        }
        let st = match fs.stat(h.path()) { Ok(s) => s, Err(e) => return (e, 0) };
        trace!(self, "QUERY_INFO '{}' type {} class {}", h.path(), kind, class);
        let d = b + 8;
        let room = out.len().saturating_sub(d);
        if room < 600 { return (INVALID_PARAMETER, 0) }
        let o = &mut out[d..];
        o[..600].fill(0);
        let t = if st.time != 0 { st.time } else { self.now };
        let a = attrs(h.path(), &st);
        let (need, variable) = match (kind, class) {
            (1, 4) => { basic(o, 0, t, a); (40, false) }
            (1, 5) => { standard(o, 0, &st, h.delete); (24, false) }
            (1, 6) => { wr64(o, 0, st.id); (8, false) }
            (1, 7) | (1, 16) | (1, 17) => (4, false),
            (1, 8) => { wr32(o, 0, 0x001f_01ff); (4, false) }
            (1, 14) => (8, false),
            (1, 18) => {
                basic(o, 0, t, a);
                standard(o, 40, &st, h.delete);
                wr64(o, 64, st.id);
                wr32(o, 76, 0x001f_01ff);
                let name = leaf(h.path());
                let mut full = [0u8; PATH_MAX + 2];
                full[0] = b'\\';
                let pl = h.len.min(PATH_MAX);
                full[1..1 + pl].copy_from_slice(&h.path[..pl]);
                for c in &mut full[1..1 + pl] { if *c == b'/' { *c = b'\\' } }
                let fullname = core::str::from_utf8(&full[..1 + pl]).unwrap_or(name);
                let nl = put_utf16(o, 100, fullname).unwrap_or(0);
                wr32(o, 96, nl as u32);
                (100 + nl, true)
            }
            (1, 22) => {
                if st.dir { (0, true) } else {
                    let nl = put_utf16(o, 24, "::$DATA").unwrap_or(0);
                    wr32(o, 4, nl as u32);
                    wr64(o, 8, st.size);
                    wr64(o, 16, alloc(st.size));
                    (24 + nl, true)
                }
            }
            (1, 34) => {
                for k in 0..4 { wr64(o, 8 * k, t) }
                wr64(o, 32, alloc(st.size));
                wr64(o, 40, st.size);
                wr32(o, 48, a);
                (56, false)
            }
            (1, 35) => { wr32(o, 0, a); (8, false) }
            (2, 1) => {
                wr64(o, 0, self.now);
                wr32(o, 8, 0x464d_3101);
                let nl = put_utf16(o, 18, SHARE).unwrap_or(0);
                wr32(o, 12, nl as u32);
                (18 + nl, true)
            }
            (2, 3) | (2, 7) => {
                let (total, free) = fs.space();
                let unit = 4096u64;
                wr64(o, 0, total / unit);
                wr64(o, 8, free / unit);
                if class == 7 {
                    wr64(o, 16, free / unit);
                    wr32(o, 24, 8);
                    wr32(o, 28, 512);
                    (32, false)
                } else {
                    wr32(o, 16, 8);
                    wr32(o, 20, 512);
                    (24, false)
                }
            }
            (2, 4) => { wr32(o, 0, 7); (8, false) }
            (2, 5) => {
                wr32(o, 0, 0x2 | 0x4); // case-preserved names, Unicode on disk
                wr32(o, 4, 255);
                let nl = put_utf16(o, 12, "FAT32").unwrap_or(0);
                wr32(o, 8, nl as u32);
                (12 + nl, true)
            }
            (2, 11) => {
                for k in 0..4 { wr32(o, 4 * k, 512) }
                wr32(o, 16, 0x3);
                (28, false)
            }
            _ => return (NOT_SUPPORTED, 0),
        };
        let (st, len) = if need > max {
            if !variable { return (INFO_LENGTH_MISMATCH, 0) }
            (BUFFER_OVERFLOW, max)
        } else {
            (SUCCESS, need)
        };
        zero(out, b, 8);
        wr16(out, b, 9);
        wr16(out, b + 2, (HDR + 8) as u16);
        wr32(out, b + 4, len as u32);
        (st, 8 + len.max(1))
    }

    fn set_info<F: Fs>(&mut self, fs: &mut F, msg: &[u8], out: &mut [u8], chain: &mut Chain) -> (Status, usize) {
        let b = HDR;
        let kind = msg.get(b + 2).copied().unwrap_or(0);
        let class = msg.get(b + 3).copied().unwrap_or(0);
        let len = rd32(msg, b + 4) as usize;
        let off = rd16(msg, b + 8) as usize;
        let Some(i) = self.handle(msg, b + 16, chain) else { return (FILE_CLOSED, 0) };
        let data = msg.get(off..off + len).unwrap_or(&[]);
        let h = self.handles[i];
        trace!(self, "SET_INFO '{}' type {} class {}", h.path(), kind, class);
        let r = match (kind, class) {
            (1, 4) | (1, 19) | (1, 14) | (1, 16) => Ok(()),
            (1, 10) | (1, 65) => {
                let replace = if class == 65 { rd32(data, 0) & 1 != 0 } else { data.first() == Some(&1) };
                let nl = rd32(data, 16) as usize;
                let mut to = [0u8; PATH_MAX];
                match path_from(data.get(20..20 + nl).unwrap_or(&[]), &mut to) {
                    Err(e) => Err(e),
                    Ok(tn) => {
                        let t = core::str::from_utf8(&to[..tn]).unwrap_or("");
                        trace!(self, "    rename -> '{}'{}", t, if replace { " (replace)" } else { "" });
                        let from = h.path();
                        let mut r = Ok(());
                        if t.eq_ignore_ascii_case(from) && t != from {
                            // only the case changes
                        } else if let Ok(st) = fs.stat(t) {
                            r = if !replace { Err(OBJECT_NAME_COLLISION) } else if st.dir { Err(ACCESS_DENIED) } else {
                                fs.remove(t)
                            };
                        }
                        let r = r.and_then(|_| fs.rename(from, t));
                        if r.is_ok() {
                            let hm = &mut self.handles[i];
                            hm.path = to;
                            hm.len = tn;
                        }
                        r
                    }
                }
            }
            (1, 13) | (1, 64) => {
                let del = if class == 64 { rd32(data, 0) & 1 != 0 } else { data.first().copied().unwrap_or(0) != 0 };
                if del && h.dir && h.len == 0 {
                    Err(ACCESS_DENIED)
                } else if del && h.dir {
                    let mut any = false;
                    let mut c = 0;
                    let _ = fs.list(h.path(), &mut c, &mut |_, _| { any = true; false });
                    if any { Err(DIRECTORY_NOT_EMPTY) } else { Ok(()) }
                } else {
                    Ok(())
                }
                .map(|_| self.handles[i].delete = del)
            }
            (1, 20) => if h.dir { Err(INVALID_PARAMETER) } else { fs.truncate(h.path(), rd64(data, 0)) },
            (2, _) | (3, _) => Ok(()),
            _ => Err(NOT_SUPPORTED),
        };
        if let Err(e) = r { return (e, 0) }
        zero(out, b, 2);
        wr16(out, b, 2);
        (SUCCESS, 2)
    }
}

impl Default for Server {
    fn default() -> Self { Server::new() }
}

// ---- the srvsvc pipe: the shares' list, by DCE/RPC (MS-RPCE) and NetrShareEnumAll (MS-SRVS 3.1.4.8) ----

/// The largest RPC answer kept.
const PIPE_MAX: usize = 512;
const SRVSVC: [u8; 16] = [0xc8, 0x4f, 0x32, 0x4b, 0x70, 0x16, 0xd3, 0x01, 0x12, 0x78, 0x5a, 0x47, 0xbf, 0x6e, 0xe1, 0x88];
const NDR: [u8; 20] = [0x04, 0x5d, 0x88, 0x8a, 0xeb, 0x1c, 0xc9, 0x11, 0x9f, 0xe8, 0x08, 0x00, 0x2b, 0x10, 0x48, 0x60,
    2, 0, 0, 0];

/// A conformant varying string (UTF-16, with its zero) at o: where the next thing goes (4-aligned).
fn ndr_string(b: &mut [u8], o: usize, s: &str) -> usize {
    let n = s.encode_utf16().count() as u32 + 1;
    wr32(b, o, n);
    wr32(b, o + 4, 0);
    wr32(b, o + 8, n);
    let k = put_utf16(b, o + 12, s).unwrap_or(0);
    wr16(b, o + 12 + k, 0);
    o + 12 + ((k + 2 + 3) & !3)
}

/// One RPC PDU in, its answer out (a bind_ack, a response, or a fault): the answer's length, 0 for none.
fn rpc(req: &[u8], out: &mut [u8; PIPE_MAX]) -> usize {
    if req.len() < 16 || req[0] != 5 {
        return 0;
    }
    let (ptype, call) = (req[2], rd32(req, 12));
    out.fill(0);
    out[..8].copy_from_slice(&[5, 0, 0, 0x03, 0x10, 0, 0, 0]);
    wr32(out, 12, call);
    let n = match ptype {
        11 => {
            // bind: the srvsvc context with NDR accepted, any other (NDR64, bind time features) refused
            out[2] = 12;
            wr16(out, 16, 4280);
            wr16(out, 18, 4280);
            wr32(out, 20, 0x53f0);
            let addr = b"\\PIPE\\srvsvc\0";
            wr16(out, 24, addr.len() as u16);
            put(out, 26, addr);
            let mut o = (26 + addr.len() + 3) & !3;
            let count = req.get(24).copied().unwrap_or(0) as usize;
            out[o] = count as u8;
            o += 4;
            let mut at = 28;
            for _ in 0..count.min(8) {
                let k = req.get(at + 2).copied().unwrap_or(0) as usize;
                let abs_ok = req.get(at + 4..at + 20) == Some(&SRVSVC[..]);
                let ndr_ok = (0..k).any(|t| req.get(at + 24 + 20 * t..at + 44 + 20 * t) == Some(&NDR[..]));
                if abs_ok && ndr_ok && o + 24 <= PIPE_MAX {
                    put(out, o + 4, &NDR);
                } else {
                    wr16(out, o, 2); // provider rejection
                    wr16(out, o + 2, 2); // proposed transfer syntaxes not supported
                }
                o += 24;
                at += 24 + 20 * k;
            }
            o
        }
        0 => {
            let opnum = rd16(req, 22);
            if opnum != 15 {
                out[2] = 3; // fault: nca_s_op_rng_error
                wr32(out, 24, 0x1c01_0002);
                32
            } else {
                // NetrShareEnumAll: the level asked for, after the server's name (a unique pointer to a string)
                let mut q = 24;
                if rd32(req, q) != 0 {
                    let chars = rd32(req, q + 12) as usize;
                    q += 16 + ((chars * 2 + 3) & !3);
                } else {
                    q += 4;
                }
                let level = if rd32(req, q) == 0 { 0 } else { 1 };
                out[2] = 2;
                let mut o = 24;
                let shares: [(&str, u32, &str); 2] = [(SHARE, 0, "FM-1 card"), ("IPC$", 0x8000_0003, "IPC")];
                wr32(out, o, level);
                wr32(out, o + 4, level);
                wr32(out, o + 8, 0x0002_0000);
                wr32(out, o + 12, shares.len() as u32);
                wr32(out, o + 16, 0x0002_0004);
                wr32(out, o + 20, shares.len() as u32);
                o += 24;
                let mut r = 0x0002_0008;
                for (_, kind, _) in shares {
                    wr32(out, o, r);
                    r += 4;
                    o += 4;
                    if level == 1 {
                        wr32(out, o, kind);
                        wr32(out, o + 4, r);
                        r += 4;
                        o += 8;
                    }
                }
                for (name, _, remark) in shares {
                    o = ndr_string(out, o, name);
                    if level == 1 {
                        o = ndr_string(out, o, remark);
                    }
                }
                wr32(out, o, shares.len() as u32); // TotalEntries
                wr32(out, o + 4, 0x0002_0100); // ResumeHandle
                wr32(out, o + 8, 0);
                wr32(out, o + 12, 0); // WERR_OK
                o + 16
            }
        }
        _ => return 0,
    };
    wr16(out, 8, n as u16);
    if out[2] != 12 {
        wr32(out, 16, (n - 24) as u32); // alloc_hint
        wr16(out, 20, rd16(req, 20)); // the context
    }
    n
}

/// QUERY_DIRECTORY with no room for even one entry.
const BUFFER_OVERFLOW_SMALL: Status = 0xC000_0023; // STATUS_BUFFER_TOO_SMALL

fn small(out: &mut [u8], size: u16) -> usize {
    out[HDR..HDR + 4].fill(0);
    wr16(out, HDR, size);
    4
}

fn alloc(size: u64) -> u64 {
    (size + 4095) & !4095
}

fn attrs(path: &str, st: &Stat) -> u32 {
    let mut a = if st.dir { ATTR_DIRECTORY } else { ATTR_ARCHIVE };
    if leaf(path).starts_with('.') { a |= ATTR_HIDDEN }
    a
}

fn basic(o: &mut [u8], at: usize, t: u64, a: u32) {
    for k in 0..4 { wr64(o, at + 8 * k, t) }
    wr32(o, at + 32, a);
}

fn standard(o: &mut [u8], at: usize, st: &Stat, delete: bool) {
    wr64(o, at, alloc(st.size));
    wr64(o, at + 8, st.size);
    wr32(o, at + 16, 1);
    o[at + 20] = delete as u8;
    o[at + 21] = st.dir as u8;
}

/// QUERY_DIRECTORY's entries, one after another, 8-byte aligned.
struct Writer<'a> {
    buf: &'a mut [u8],
    pos: usize,
    last: Option<usize>,
    count: usize,
    single: bool,
    class: u8,
}

impl Writer<'_> {
    /// Adds one: false if it doesn't fit (or one is all that's asked for and there is one).
    fn entry(&mut self, name: &str, st: &Stat, now: u64) -> bool {
        if self.single && self.count > 0 { return false }
        let at = align8(self.pos);
        let fixed = match self.class { 1 => 64, 2 => 68, 3 => 94, 12 => 12, 37 => 104, _ => 80 };
        let nl = utf16_len(name);
        if at + fixed + nl > self.buf.len() { return false }
        let o = &mut self.buf[at..at + fixed + nl];
        o.fill(0);
        let t = if st.time != 0 { st.time } else { now };
        let a = attrs(name, st);
        if self.class == 12 {
            wr32(o, 8, nl as u32);
        } else {
            for k in 0..4 { wr64(o, 8 + 8 * k, t) }
            wr64(o, 40, st.size);
            wr64(o, 48, alloc(st.size));
            wr32(o, 56, a);
            wr32(o, 60, nl as u32);
            if self.class == 37 { wr64(o, 96, st.id) }
            if self.class == 38 { wr64(o, 72, st.id) }
        }
        put_utf16(o, fixed, name);
        if let Some(l) = self.last { wr32(self.buf, l, (at - l) as u32) }
        self.last = Some(at);
        self.pos = at + fixed + nl;
        self.count += 1;
        true
    }
}

/// SPNEGO NegTokenResp, accept-incomplete, with the NTLMSSP challenge: its length.
fn wrap_challenge(tok: &[u8], out: &mut [u8]) -> usize {
    fn der_len(n: usize) -> usize { if n < 128 { 1 } else if n < 256 { 2 } else { 3 } }
    fn put_len(out: &mut [u8], at: usize, n: usize) -> usize {
        if n < 128 { out[at] = n as u8; 1 } else if n < 256 { out[at] = 0x81; out[at + 1] = n as u8; 2 } else {
            out[at] = 0x82;
            out[at + 1] = (n >> 8) as u8;
            out[at + 2] = n as u8;
            3
        }
    }
    let octet = 1 + der_len(tok.len()) + tok.len();
    let a2 = 1 + der_len(octet) + octet;
    let a1 = 2 + NTLMSSP_OID.len();
    let a0 = 5;
    let seq = a0 + a1 + a2;
    let total = 1 + der_len(seq) + seq;
    let outer = 1 + der_len(total) + total;
    if out.len() < outer { return 0 }
    let mut p = 0;
    out[p] = 0xa1; p += 1;
    p += put_len(out, p, total);
    out[p] = 0x30; p += 1;
    p += put_len(out, p, seq);
    out[p..p + 5].copy_from_slice(&[0xa0, 0x03, 0x0a, 0x01, 0x01]); p += 5;
    out[p] = 0xa1; p += 1;
    out[p] = NTLMSSP_OID.len() as u8; p += 1;
    out[p..p + NTLMSSP_OID.len()].copy_from_slice(&NTLMSSP_OID); p += NTLMSSP_OID.len();
    out[p] = 0xa2; p += 1;
    p += put_len(out, p, octet);
    out[p] = 0x04; p += 1;
    p += put_len(out, p, tok.len());
    out[p..p + tok.len()].copy_from_slice(tok); p += tok.len();
    p
}

#[cfg(feature = "trace")]
fn name(cmd: u16) -> &'static str {
    ["NEGOTIATE", "SESSION_SETUP", "LOGOFF", "TREE_CONNECT", "TREE_DISCONNECT", "CREATE", "CLOSE", "FLUSH", "READ",
        "WRITE", "LOCK", "IOCTL", "CANCEL", "ECHO", "QUERY_DIRECTORY", "CHANGE_NOTIFY", "QUERY_INFO", "SET_INFO"]
        .get(cmd as usize).copied().unwrap_or("?")
}
