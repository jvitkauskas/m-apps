// SPDX-License-Identifier: MIT
//! What a WAV file says of itself, and its samples as 16-bit ones.
use kit::fat::files::{Fail, Files};

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Wave {
    pub rate: u32,
    pub channels: u32,
    pub bits: u32,
    float: bool,
    /// Where the sound is in the file.
    pub at: u32,
    pub bytes: u32,
}

fn le16(b: &[u8]) -> u32 {
    u32::from(u16::from_le_bytes([b[0], b[1]]))
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

impl Wave {
    /// None if it isn't a WAV file with sound this plays: PCM of 8 to 32 bits, or 32-bit float.
    pub fn read(files: &mut Files, path: &str) -> Result<Option<Wave>, Fail> {
        let mut b = [0u8; 40];
        let size = files.info(path)?.size;
        if files.read(path, 0, &mut b[..12])? < 12 || &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" {
            return Ok(None);
        }
        let (mut at, mut w) = (12u32, Wave::default());
        // Other programs put a few chunks of their own before the sound.
        for _ in 0..64 {
            if files.read(path, at, &mut b[..8])? < 8 {
                break;
            }
            let (data, length) = (at + 8, le32(&b[4..]));
            if &b[..4] == b"fmt " {
                let n = files.read(path, data, &mut b[..40.min(length as usize)])?;
                if n < 16 {
                    return Ok(None);
                }
                let format = if le16(&b) == 0xfffe && n >= 26 { le16(&b[24..]) } else { le16(&b) };
                (w.channels, w.rate, w.bits, w.float) = (le16(&b[2..]), le32(&b[4..]), le16(&b[14..]), format == 3);
                let known = format == 1 && [8, 16, 24, 32].contains(&w.bits) || format == 3 && w.bits == 32;
                if !known || !(1..=8).contains(&w.channels) || !(4000..=192_000).contains(&w.rate) {
                    return Ok(None);
                }
            } else if &b[..4] == b"data" {
                // One cut short, or never finished, says more than there is.
                w.at = data;
                w.bytes = length.min(size.saturating_sub(data));
                if length == 0 {
                    w.bytes = size.saturating_sub(data);
                }
                w.bytes -= if w.rate == 0 { 0 } else { w.bytes % w.frame() };
                return Ok((w.rate != 0 && w.bytes != 0).then_some(w));
            }
            let Some(next) = data.checked_add(length).and_then(|n| n.checked_add(length & 1)) else { break };
            at = next;
        }
        Ok(None)
    }

    /// The bytes of one frame.
    pub fn frame(&self) -> u32 {
        self.channels * self.bits / 8
    }

    pub fn frames(&self) -> u32 {
        self.bytes / self.frame()
    }

    pub fn seconds(&self) -> u32 {
        self.frames().div_ceil(self.rate)
    }

    fn sample(&self, b: &[u8]) -> i32 {
        match self.bits {
            8 => (i32::from(b[0]) - 128) << 8,
            16 => i32::from(i16::from_le_bytes([b[0], b[1]])),
            24 => i32::from(i16::from_le_bytes([b[1], b[2]])),
            _ if self.float => (f32::from_bits(le32(b)) * 32767.0) as i32,
            _ => i32::from(i16::from_le_bytes([b[2], b[3]])),
        }
        .clamp(-32768, 32767)
    }

    /// A frame's left and right: a mono sound's one, or the first two of more.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    pub fn both(&self, frame: &[u8]) -> (i32, i32) {
        let left = self.sample(frame);
        (left, if self.channels > 1 { self.sample(&frame[(self.bits / 8) as usize..]) } else { left })
    }

    /// How loud it is along its length, 0 to 255 each: from a piece at each place, so a long sound takes no longer.
    pub fn peaks(&self, files: &mut Files, path: &str, out: &mut [u8]) -> Result<(), Fail> {
        let (n, frame) = (out.len() as u32, self.frame());
        let mut b = [0u8; 512];
        for (i, out) in out.iter_mut().enumerate() {
            let at = self.at + self.frames() / n * i as u32 * frame;
            let got = files.read(path, at, &mut b)?;
            let peak = b[..got].chunks_exact(frame as usize).map(|f| self.sample(f).unsigned_abs()).max();
            *out = (peak.unwrap_or(0) >> 7).min(255) as u8;
        }
        Ok(())
    }
}
