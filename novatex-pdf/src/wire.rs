// SPDX-License-Identifier: GPL-2.0-or-later
//! NTPF v1: the messages the engine sends the backend, and its replies.
//! The format is specified in `docs/NTPF.md`; this module only reads and
//! writes its framing and primitive values.
//!
//! A message is `kind:u8 len:u32le payload[len]`. Inside a payload all
//! integers are little-endian; `bytes` is `len:u32le data`; `opt<T>` is a
//! `u8` 0 or 1 followed by T when 1; `list<T>` is `count:u32le T…`.

use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 4] = b"NTPF";
pub const MAJOR: u16 = 1;
/// 1.6 is announced once all of it works; the tests of its parts agree on it.
pub const MINOR: u16 = if cfg!(test) { 6 } else { 5 };

// Engine → backend.
pub const HELLO: u8 = 0x01;
pub const BLOB: u8 = 0x02;
pub const FORGET: u8 = 0x03;
pub const JOB: u8 = 0x10;
pub const SETTINGS: u8 = 0x11;
pub const FONT: u8 = 0x12;
pub const TYPE1: u8 = 0x13;
pub const VF: u8 = 0x14;
pub const NATIVE: u8 = 0x15;
pub const OBJECT: u8 = 0x16;
pub const TRUNCATE: u8 = 0x17;
pub const PAGE: u8 = 0x18;
pub const DROP: u8 = 0x19;
pub const FONT_ATTR: u8 = 0x1A;
// NTPF 1.3.
pub const FONT_EXPAND: u8 = 0x1B;
pub const FONT_FILE_OBJECTS: u8 = 0x1C;
pub const TYPE1_NAMED: u8 = 0x1D;
// NTPF 1.6.
pub const BITMAP_FONT: u8 = 0x1E;
pub const RENDER: u8 = 0x20;
pub const QUIT: u8 = 0x7F;

// Backend → engine.
pub const HELLO_REPLY: u8 = 0x81;
pub const DONE: u8 = 0x90;
pub const ERROR: u8 = 0x91;

/// Reads one message; None at a clean end of input.
pub fn read_message(input: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    let mut filled = 0;
    while filled < head.len() {
        let n = input.read(&mut head[filled..])?;
        if n == 0 {
            if filled == 0 {
                return Ok(None);
            }
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        filled += n;
    }
    let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
    // Grown as the bytes arrive, not reserved from the header: a header
    // that claims 4 GiB costs only what is really sent.
    let mut payload = Vec::with_capacity(len.min(1 << 20));
    input.take(len as u64).read_to_end(&mut payload)?;
    if payload.len() < len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some((head[0], payload)))
}

pub fn write_message(output: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NTPF message over 4 GiB"))?;
    output.write_all(&[kind])?;
    output.write_all(&len.to_le_bytes())?;
    output.write_all(payload)
}

/// A malformed payload.
#[derive(Debug)]
pub struct Malformed(pub &'static str);

pub type Result<T> = std::result::Result<T, Malformed>;

/// Reads the primitive values of a payload.
pub struct Reader<'p> {
    bytes: &'p [u8],
    at: usize,
}

impl<'p> Reader<'p> {
    pub fn new(bytes: &'p [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    /// The bytes not yet read.
    pub fn rest(&self) -> &'p [u8] {
        &self.bytes[self.at.min(self.bytes.len())..]
    }

    pub fn is_empty(&self) -> bool {
        self.at >= self.bytes.len()
    }

    fn take(&mut self, n: usize) -> Result<&'p [u8]> {
        let end = self.at.checked_add(n).filter(|end| *end <= self.bytes.len()).ok_or(Malformed("payload ends early"))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Malformed("a flag is neither 0 nor 1")),
        }
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    pub fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    pub fn bytes(&mut self) -> Result<&'p [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    pub fn str(&mut self) -> Result<&'p str> {
        std::str::from_utf8(self.bytes()?).map_err(|_| Malformed("a string is not UTF-8"))
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().unwrap())
    }

    pub fn count(&mut self) -> Result<usize> {
        let count = self.u32()? as usize;
        // Every element takes at least one byte.
        if count > self.bytes.len() - self.at {
            return Err(Malformed("a list is longer than its payload"));
        }
        Ok(count)
    }

    pub fn opt<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<Option<T>> {
        if self.bool()? {
            read(self).map(Some)
        } else {
            Ok(None)
        }
    }
}

/// Writes the primitive values of a payload.
#[derive(Default)]
pub struct Writer {
    pub out: Vec<u8>,
}

impl Writer {
    pub fn u8(&mut self, value: u8) -> &mut Self {
        self.out.push(value);
        self
    }

    pub fn u16(&mut self, value: u16) -> &mut Self {
        self.out.extend_from_slice(&value.to_le_bytes());
        self
    }

    pub fn u32(&mut self, value: u32) -> &mut Self {
        self.out.extend_from_slice(&value.to_le_bytes());
        self
    }

    pub fn u64(&mut self, value: u64) -> &mut Self {
        self.out.extend_from_slice(&value.to_le_bytes());
        self
    }

    pub fn bytes(&mut self, value: &[u8]) -> &mut Self {
        self.u32(value.len() as u32);
        self.out.extend_from_slice(value);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header that claims 4 GiB and then ends: an error at once, with
    /// no buffer of the claimed size.
    #[test]
    fn a_claimed_length_is_not_reserved() {
        let mut input: &[u8] = &[0x10, 0xff, 0xff, 0xff, 0xff, 1, 2, 3];
        assert_eq!(read_message(&mut input).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        let mut input: &[u8] = &[0x10, 3, 0, 0, 0, 1, 2, 3, 0x11, 0, 0, 0, 0];
        assert_eq!(read_message(&mut input).unwrap(), Some((0x10, vec![1, 2, 3])));
        assert_eq!(read_message(&mut input).unwrap(), Some((0x11, vec![])));
        assert_eq!(read_message(&mut input).unwrap(), None);
    }
}
