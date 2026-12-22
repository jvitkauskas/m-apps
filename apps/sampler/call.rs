// SPDX-License-Identifier: MIT
//! A firmware can open the sampler and be told what came of it. It leaves CALL.TXT in the app's folder, lines of
//! `name=value`, and starts the app from that folder as the launcher does (kit/app.rs's AppLaunch):
//! - `back=` its own, which the answer gives back
//! - `from=` its name
//! - `tag=`, `page=` and `for=` the place that asked, to show: "T3", "EDIT" and "slice"
//! - `look=` its colours (look.rs's Theme)
//!
//! The answer is REPLY.TXT beside it: `back=` as it was, `result=saved`, `nothing` or `failed`, and `file=` the WAV.
//! Then the call is taken away, and the unit starts again on its firmware.
use kit::fat::files::{Fail, Files};

const CALL: &str = "./CALL.TXT";
const REPLY: &str = "./REPLY.TXT";
const MOST: usize = 384;

pub struct Call {
    note: [u8; MOST],
    len: usize,
}

/// The value of `name` in a note, or nothing.
fn value<'a>(note: &'a [u8], name: &[u8]) -> &'a [u8] {
    note.split(|&b| b == b'\n' || b == b'\r')
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(b"="))
        .unwrap_or(&[])
}

impl Call {
    /// The call, if there is one.
    pub fn read(files: &mut Files) -> Option<Call> {
        let mut c = Call { note: [0; MOST], len: 0 };
        c.len = files.read(CALL, 0, &mut c.note).ok()?;
        Some(c)
    }

    fn text(&self) -> &[u8] {
        &self.note[..self.len.min(MOST)]
    }

    pub fn from(&self) -> &[u8] {
        value(self.text(), b"from")
    }

    pub fn purpose(&self) -> &[u8] {
        value(self.text(), b"for")
    }

    pub fn tag(&self) -> &[u8] {
        value(self.text(), b"tag")
    }

    pub fn page(&self) -> &[u8] {
        value(self.text(), b"page")
    }

    pub fn look(&self) -> &[u8] {
        value(self.text(), b"look")
    }

    /// Answers it. The call goes last: one still there says the sampler never got this far.
    pub fn answer(&self, files: &mut Files, result: &str, file: &[u8]) -> Result<(), Fail> {
        let mut reply = [0; MOST + 64];
        let mut n = 0;
        let parts: [&[u8]; 7] =
            [b"back=", value(self.text(), b"back"), b"\nresult=", result.as_bytes(), b"\nfile=", file, b"\n"];
        for p in parts {
            let k = p.len().min(reply.len() - n);
            reply[n..n + k].copy_from_slice(&p[..k]);
            n += k;
        }
        match files.remove(REPLY) {
            Ok(()) | Err(Fail::NotFound) => {}
            Err(e) => return Err(e),
        }
        files.create(REPLY, false)?;
        files.write(REPLY, 0, &reply[..n])?;
        files.flush()?;
        files.remove(CALL)?;
        Ok(files.flush()?)
    }
}
