// SPDX-License-Identifier: MIT
//! Bounded, single-request HTTP framing. Upload bodies are raw bytes, never multipart.
pub const MAX_FILE: u32 = 2 * 1024 * 1024;
pub struct Header {
    bytes: [u8; 2048],
    len: usize,
}
#[derive(Clone, Copy)]
pub enum Request {
    Page,
    Favicon,
    Upload { size: u32, name: [u8; 80] },
}
impl Header {
    pub const fn new() -> Self {
        Self {
            bytes: [0; 2048],
            len: 0,
        }
    }
    pub fn push(&mut self, b: u8) -> Result<bool, &'static str> {
        if self.len == self.bytes.len() {
            return Err("HEADERS TOO LARGE");
        }
        self.bytes[self.len] = b;
        self.len += 1;
        Ok(self.len >= 4 && self.bytes[self.len - 4..self.len] == *b"\r\n\r\n")
    }
    pub fn parse(&self, token: &[u8; 16]) -> Result<Request, &'static str> {
        let mut lines = self.bytes[..self.len].split(|b| *b == b'\n');
        let first = lines.next().ok_or("BAD REQUEST")?;
        let mut words = first
            .strip_suffix(b"\r")
            .ok_or("BAD REQUEST")?
            .split(|b| *b == b' ');
        let method = words.next().ok_or("BAD METHOD")?;
        let path = words.next().ok_or("BAD PATH")?;
        let version = words.next().ok_or("BAD VERSION")?;
        if version != b"HTTP/1.1" || words.next().is_some() {
            return Err("BAD HTTP VERSION");
        }
        let favicon = method == b"GET" && path == b"/favicon.ico";
        let page = method == b"GET" && path == b"/";
        let upload =
            method == b"POST" && path.len() == 17 && path[0] == b'/' && &path[1..] == token;
        if !favicon && !page && !upload {
            return Err("WRONG RECEIVE ADDRESS");
        }
        let mut length = None;
        let mut name = None;
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let line = line.strip_suffix(b"\r").ok_or("BAD HEADER")?;
            if line.is_empty() {
                continue;
            }
            let pos = line.iter().position(|b| *b == b':').ok_or("BAD HEADER")?;
            let key = &line[..pos];
            let mut val = &line[pos + 1..];
            while val.first() == Some(&b' ') {
                val = &val[1..];
            }
            if key.eq_ignore_ascii_case(b"Transfer-Encoding") || key.eq_ignore_ascii_case(b"Expect")
            {
                return Err("UNSUPPORTED FRAMING");
            }
            if key.eq_ignore_ascii_case(b"Content-Length") {
                if length.is_some() || val.is_empty() {
                    return Err("BAD LENGTH");
                }
                let mut n = 0u32;
                for b in val {
                    if !b.is_ascii_digit() {
                        return Err("BAD LENGTH");
                    }
                    n = n
                        .checked_mul(10)
                        .and_then(|n| n.checked_add((b - b'0') as u32))
                        .ok_or("BAD LENGTH")?;
                }
                length = Some(n);
            }
            if key.eq_ignore_ascii_case(b"X-Filename") {
                if name.is_some() {
                    return Err("DUPLICATE FILENAME");
                }
                name = Some(filename(val)?);
            }
        }
        if method == b"GET" {
            if length.unwrap_or(0) != 0 {
                return Err("UNEXPECTED BODY");
            }
            return Ok(if favicon {
                Request::Favicon
            } else {
                Request::Page
            });
        }
        if method != b"POST" {
            return Err("BAD METHOD");
        }
        let size = length.ok_or("CONTENT LENGTH REQUIRED")?;
        if size == 0 || size > MAX_FILE {
            return Err("FILE MUST BE 1 BYTE TO 2 MIB");
        }
        Ok(Request::Upload {
            size,
            name: name.ok_or("FILENAME REQUIRED")?,
        })
    }
}
fn filename(input: &[u8]) -> Result<[u8; 80], &'static str> {
    let mut out = [0; 80];
    let mut i = 0;
    let mut n = 0;
    while i < input.len() {
        if n >= 79 {
            return Err("FILENAME TOO LONG");
        }
        let b = if input[i] == b'%' {
            if i + 2 >= input.len() {
                return Err("BAD FILENAME");
            }
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            let a = hex(input[i + 1]).ok_or("BAD FILENAME")?;
            let b = hex(input[i + 2]).ok_or("BAD FILENAME")?;
            i += 3;
            a * 16 + b
        } else {
            let b = input[i];
            i += 1;
            b
        };
        if b < 32 || b == 127 || b"/\\:*?\"<>|".contains(&b) {
            return Err("UNSAFE FILENAME");
        }
        out[n] = b;
        n += 1;
    }
    if n < 6
        || !out[n - 5..n].eq_ignore_ascii_case(b".fwsc")
        || core::str::from_utf8(&out[..n]).is_err()
    {
        return Err("SELECT A .FWSC PACKAGE");
    }
    Ok(out)
}
pub const PAGE:&[u8]=br##"<!doctype html><meta name="viewport" content="width=device-width"><title>M-Deck custom firmware</title><style>body{background:#151213;color:#efe8e1;font:18px system-ui;max-width:38em;margin:3em auto;padding:1em}h1{color:#42f5f5}button,input{font:inherit;padding:1em;margin:1em 0}button{background:#42f5f5;border:0;border-radius:8px}small{color:#a39a94}</style><h1>M-Deck</h1><h2>Save custom firmware to SD</h2><p>Choose an FM-1 .fwsc package, up to 2 MiB. Your phone or computer must be on the same WiFi network.</p><input id="file" type="file" accept=".fwsc"><br><button id="send">Upload to m-card</button><p id="status"></p><small>Uploading does not install firmware. Confirm installation on the FM-1 separately. Existing versions are kept.</small><script>document.getElementById('send').onclick=async()=>{let f=document.getElementById('file').files[0];if(!f||!f.name.toLowerCase().endsWith('.fwsc')||f.size<1||f.size>2097152){document.getElementById('status').textContent='Choose a .fwsc file up to 2 MiB.';return}document.getElementById('send').disabled=true;document.getElementById('status').textContent='Uploading...';try{let r=await fetch('/0000000000000000',{method:'POST',headers:{'X-Filename':encodeURIComponent(f.name),'Content-Type':'application/octet-stream'},body:f});document.getElementById('status').textContent=await r.text()}catch(e){document.getElementById('status').textContent='Upload interrupted. Check the FM-1 and start Receive again.'}document.getElementById('send').disabled=false}</script>"##;

/// Embed the per-session upload route; visitors only type the plain device URL.
pub fn page(out: &mut [u8], token: &[u8; 16]) -> Option<usize> {
    if out.len() < PAGE.len() {
        return None;
    }
    let at = PAGE.windows(16).position(|w| w == b"0000000000000000")?;
    out[..PAGE.len()].copy_from_slice(PAGE);
    out[at..at + 16].copy_from_slice(token);
    Some(PAGE.len())
}
