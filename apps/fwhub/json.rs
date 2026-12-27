// SPDX-License-Identifier: MIT
//! Bounded pull parser. The input is streamed from SD, never a whole JSON document in RAM.
pub type Result<T> = core::result::Result<T, &'static str>;
pub trait Input {
    fn byte(&mut self) -> Result<Option<u8>>;
}
pub struct Json<R> {
    pub input: R,
    look: Option<u8>,
    depth: u8,
}
impl<R: Input> Json<R> {
    pub fn new(input: R) -> Self {
        Self {
            input,
            look: None,
            depth: 0,
        }
    }
    pub fn peek(&mut self) -> Result<Option<u8>> {
        loop {
            if self.look.is_none() {
                self.look = self.input.byte()?;
            }
            if self.look.is_some_and(|b| b.is_ascii_whitespace()) {
                self.look = None;
            } else {
                return Ok(self.look);
            }
        }
    }
    fn raw(&mut self) -> Result<u8> {
        self.look
            .take()
            .map(Ok)
            .unwrap_or_else(|| self.input.byte()?.ok_or("TRUNCATED JSON"))
    }
    pub fn take(&mut self, b: u8) -> Result<bool> {
        if self.peek()? == Some(b) {
            self.look = None;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub fn expect(&mut self, b: u8) -> Result<()> {
        if self.take(b)? {
            Ok(())
        } else {
            Err("INVALID JSON")
        }
    }
    fn hex(&mut self) -> Result<u16> {
        let mut n = 0;
        for _ in 0..4 {
            let b = self.raw()?;
            n = n * 16
                + match b {
                    b'0'..=b'9' => (b - b'0') as u16,
                    b'a'..=b'f' => (b - b'a' + 10) as u16,
                    b'A'..=b'F' => (b - b'A' + 10) as u16,
                    _ => return Err("BAD JSON ESCAPE"),
                };
        }
        Ok(n)
    }
    pub fn string(&mut self, out: &mut [u8]) -> Result<usize> {
        self.expect(b'"')?;
        out.fill(0);
        let mut n = 0usize;
        loop {
            let b = self.raw()?;
            let mut buf = [0; 4];
            let bytes: &[u8] = match b {
                b'"' => break,
                0..=31 => return Err("BAD JSON STRING"),
                b'\\' => {
                    let esc = self.raw()?;
                    match esc {
                        b'u' => {
                            let a = self.hex()?;
                            let code = if (0xd800..=0xdbff).contains(&a) {
                                if self.raw()? != b'\\' || self.raw()? != b'u' {
                                    return Err("BAD SURROGATE");
                                };
                                let z = self.hex()?;
                                if !(0xdc00..=0xdfff).contains(&z) {
                                    return Err("BAD SURROGATE");
                                };
                                0x10000 + ((a as u32 - 0xd800) << 10) + (z as u32 - 0xdc00)
                            } else {
                                a as u32
                            };
                            let c = char::from_u32(code).ok_or("BAD UNICODE")?;
                            c.encode_utf8(&mut buf).as_bytes()
                        }
                        b'"' | b'\\' | b'/' => {
                            buf[0] = esc;
                            &buf[..1]
                        }
                        b'n' => {
                            buf[0] = 10;
                            &buf[..1]
                        }
                        b'r' => {
                            buf[0] = 13;
                            &buf[..1]
                        }
                        b't' => {
                            buf[0] = 9;
                            &buf[..1]
                        }
                        b'b' => {
                            buf[0] = 8;
                            &buf[..1]
                        }
                        b'f' => {
                            buf[0] = 12;
                            &buf[..1]
                        }
                        _ => return Err("BAD JSON ESCAPE"),
                    }
                }
                _ => {
                    buf[0] = b;
                    &buf[..1]
                }
            };
            for &v in bytes {
                if n + 1 < out.len() {
                    out[n] = v;
                }
                n += 1;
                if n > 65536 {
                    return Err("JSON STRING TOO LONG");
                }
            }
        }
        Ok(n)
    }
    pub fn literal(&mut self, word: &[u8]) -> Result<()> {
        self.peek()?;
        for &b in word {
            if self.raw()? != b {
                return Err("BAD JSON VALUE");
            }
        }
        Ok(())
    }
    pub fn uint(&mut self) -> Result<u32> {
        self.peek()?;
        let mut n = 0u32;
        let mut digits = 0;
        let mut first = 0;
        while self.look.is_some_and(|b| b.is_ascii_digit()) {
            let b = self.look.take().ok_or("JSON NUMBER")?;
            if digits == 0 {
                first = b;
            } else if first == b'0' {
                return Err("JSON NUMBER");
            };
            n = n
                .checked_mul(10)
                .and_then(|n| n.checked_add((b - b'0') as u32))
                .ok_or("JSON NUMBER TOO LARGE")?;
            digits += 1;
            self.look = self.input.byte()?;
        }
        if digits == 0 {
            Err("JSON NUMBER")
        } else {
            Ok(n)
        }
    }
    pub fn optional_string(&mut self, out: &mut [u8]) -> Result<()> {
        if self.peek()? == Some(b'n') {
            self.literal(b"null")?;
            out.fill(0);
        } else {
            let n = self.string(out)?;
            if n >= out.len() {
                return Err("JSON FIELD TOO LONG");
            }
        }
        Ok(())
    }
    pub fn skip(&mut self) -> Result<()> {
        if self.depth >= 16 {
            return Err("JSON TOO DEEP");
        };
        self.depth += 1;
        let result = (|| {
            match self.peek()?.ok_or("TRUNCATED JSON")? {
                b'{' => {
                    self.expect(b'{')?;
                    if !self.take(b'}')? {
                        loop {
                            self.string(&mut [])?;
                            self.expect(b':')?;
                            self.skip()?;
                            if self.take(b'}')? {
                                break;
                            }
                            self.expect(b',')?;
                        }
                    }
                }
                b'[' => {
                    self.expect(b'[')?;
                    if !self.take(b']')? {
                        loop {
                            self.skip()?;
                            if self.take(b']')? {
                                break;
                            }
                            self.expect(b',')?;
                        }
                    }
                }
                b'"' => {
                    self.string(&mut [])?;
                }
                b't' => self.literal(b"true")?,
                b'f' => self.literal(b"false")?,
                b'n' => self.literal(b"null")?,
                b'-' | b'0'..=b'9' => {
                    self.take(b'-')?;
                    self.uint()?;
                    if self.take(b'.')? {
                        let mut n = 0;
                        while self.look.is_some_and(|b| b.is_ascii_digit()) {
                            self.look = self.input.byte()?;
                            n += 1;
                        }
                        if n == 0 {
                            return Err("JSON NUMBER");
                        }
                    }
                    if self.take(b'e')? || self.take(b'E')? {
                        if !self.take(b'+')? {
                            self.take(b'-')?;
                        }
                        self.uint()?;
                    }
                }
                _ => return Err("BAD JSON VALUE"),
            };
            Ok(())
        })();
        self.depth -= 1;
        result
    }
    pub fn end(&mut self) -> Result<()> {
        if self.peek()?.is_none() {
            Ok(())
        } else {
            Err("TRAILING JSON")
        }
    }
}
