// SPDX-License-Identifier: GPL-2.0-or-later
//
// The decoding of Huffman codes follows zlib's puff.c, in Rust and altered:
// this is not the original software. The notice of puff.c:
//
//   Copyright (C) 2002-2013 Mark Adler, all rights reserved
//   version 2.3, 21 Jan 2013
//
//   This software is provided 'as-is', without any express or implied
//   warranty.  In no event will the author be held liable for any damages
//   arising from the use of this software.
//
//   Permission is granted to anyone to use this software for any purpose,
//   including commercial applications, and to alter it and redistribute it
//   freely, subject to the following restrictions:
//
//   1. The origin of this software must not be misrepresented; you must not
//      claim that you wrote the original software. If you use this software
//      in a product, an acknowledgment in the product documentation would be
//      appreciated but is not required.
//   2. Altered source versions must be plainly marked as such, and must not be
//      misrepresented as being the original software.
//   3. This notice may not be removed or altered from any source distribution.
//
//   Mark Adler    madler@alumni.caltech.edu
//
// Changed by TeXNova between 2026-12-16 and 2026-12-24.
//! A zlib (RFC 1950) and DEFLATE (RFC 1951) decoder for the PDF streams
//! and PNG data that image inclusion reads. pdfTeX gets this from zlib;
//! only decompression is needed, since included streams are copied with
//! their filters or written uncompressed.

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum InflateError {
    Damaged,
    /// The data goes on after the most bytes the caller takes.
    TooLong,
}

use InflateError::Damaged;

/// The most a compressed stream of `packed` bytes in an included file may
/// unpack to: 2 GiB, or 100 times its size up to 4 GiB, which is the most
/// a PDF can have. A4 at 1200 dpi in RGB is 0.4 GB, A0 at 600 dpi 1.7 GB.
/// Flate's own ratio goes to 1032, for a blank page; only a chain of
/// filters gives more, and a small file must not take gigabytes.
pub(crate) fn limit(packed: usize) -> usize {
    size_limit(packed).min(packed.saturating_mul(RATIO).saturating_add(1 << 26))
}

/// `limit` without Flate's ratio, for samples written wider than the data
/// has them.
pub(crate) fn size_limit(packed: usize) -> usize {
    const FREE: u64 = 1 << 31;
    const MOST: u64 = (1 << 32) - 1;
    (packed as u64).saturating_mul(100).clamp(FREE, MOST) as usize
}

/// The most Flate makes of one byte: 258 bytes from 2 bits.
pub(crate) const RATIO: usize = 1032;

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
    bits: u32,
}

impl Bits<'_> {
    fn need(&mut self, n: u32) -> Result<(), InflateError> {
        while self.bits < n {
            let byte = *self.data.get(self.pos).ok_or(Damaged)?;
            self.pos += 1;
            self.bit |= u32::from(byte) << self.bits;
            self.bits += 8;
        }
        Ok(())
    }

    fn take(&mut self, n: u32) -> Result<u32, InflateError> {
        if n == 0 {
            return Ok(0);
        }
        self.need(n)?;
        let value = self.bit & ((1 << n) - 1);
        self.bit >>= n;
        self.bits -= n;
        Ok(value)
    }

    fn align(&mut self) {
        self.bit = 0;
        self.bits = 0;
    }
}

/// A canonical Huffman code: counts per length and symbols in order.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self, InflateError> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for length in 1..16 {
            offsets[length] = offsets[length - 1] + counts[length - 1];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                symbols[usize::from(offsets[usize::from(length)])] = symbol as u16;
                offsets[usize::from(length)] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<u16, InflateError> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for length in 1..16 {
            code |= bits.take(1)? as i32;
            let count = i32::from(self.counts[length]);
            if code - count < first {
                return self.symbols.get((index + code - first) as usize).copied().ok_or(Damaged);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(Damaged)
    }
}

const LENGTH_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097,
    6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// Raw DEFLATE data. Data after the final block is ignored; a truncated
/// stream is an error unless `lenient`, when what was decoded is kept
/// (xpdf's FlateStream reads damaged streams the same way).
/// More than `most` bytes are an error in both cases, found before memory
/// is taken for them.
pub(crate) fn inflate_raw(data: &[u8], lenient: bool, most: usize) -> Result<Vec<u8>, InflateError> {
    let mut out = Out { bytes: Vec::with_capacity(data.len().saturating_mul(4).min(most)), most, sent: 0, sink: None };
    let mut bits = Bits { data, pos: 0, bit: 0, bits: 0 };
    let result = inflate_blocks(&mut bits, &mut out);
    match result {
        Ok(()) => Ok(out.bytes),
        Err(Damaged) if lenient => Ok(out.bytes),
        Err(error) => Err(error),
    }
}

/// The furthest a match reaches back.
const WINDOW: usize = 1 << 15;

/// The bytes unpacked, at most `most` more. With a sink they are handed on
/// in parts, and only what a match can reach is kept.
struct Out<'s> {
    bytes: Vec<u8>,
    most: usize,
    /// How many of `bytes` the sink has had.
    sent: usize,
    sink: Option<&'s mut dyn FnMut(&[u8])>,
}

impl Out<'_> {
    /// Takes `length` bytes, or as many as `most` leaves.
    fn room(&mut self, length: usize) -> usize {
        if self.sink.is_some() && self.bytes.len() >= 8 * WINDOW {
            self.flush();
        }
        let fits = length.min(self.most);
        self.most -= fits;
        fits
    }

    fn flush(&mut self) {
        if let Some(sink) = &mut self.sink {
            sink(&self.bytes[self.sent..]);
            let gone = self.bytes.len().saturating_sub(WINDOW);
            self.bytes.drain(..gone);
            self.sent = self.bytes.len();
        }
    }
}

fn inflate_blocks(bits: &mut Bits<'_>, out: &mut Out<'_>) -> Result<(), InflateError> {
    loop {
        let last = bits.take(1)?;
        match bits.take(2)? {
            0 => {
                bits.align();
                let at = bits.pos;
                let header = bits.data.get(at..at + 4).ok_or(Damaged)?;
                let length = usize::from(u16::from_le_bytes([header[0], header[1]]));
                let check = u16::from_le_bytes([header[2], header[3]]);
                if length as u16 != !check {
                    return Err(Damaged);
                }
                let stored = bits.data.get(at + 4..at + 4 + length).ok_or(Damaged)?;
                let fits = out.room(stored.len());
                out.bytes.extend_from_slice(&stored[..fits]);
                if fits < stored.len() {
                    return Err(InflateError::TooLong);
                }
                bits.pos = at + 4 + length;
            }
            1 => {
                let mut lengths = [0u8; 288];
                lengths[..144].fill(8);
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                lengths[280..].fill(8);
                let literal = Huffman::new(&lengths)?;
                let distance = Huffman::new(&[5u8; 30])?;
                codes(bits, out, &literal, &distance)?;
            }
            2 => {
                let literals = bits.take(5)? as usize + 257;
                let distances = bits.take(5)? as usize + 1;
                let code_lengths = bits.take(4)? as usize + 4;
                const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut lengths = [0u8; 19];
                for &index in ORDER.iter().take(code_lengths) {
                    lengths[index] = bits.take(3)? as u8;
                }
                let code = Huffman::new(&lengths)?;
                let mut all = vec![0u8; literals + distances];
                let mut index = 0;
                while index < all.len() {
                    let symbol = code.decode(bits)?;
                    match symbol {
                        0..=15 => {
                            all[index] = symbol as u8;
                            index += 1;
                        }
                        16 => {
                            let previous = *all.get(index.checked_sub(1).ok_or(Damaged)?).ok_or(Damaged)?;
                            let repeat = 3 + bits.take(2)? as usize;
                            fill(&mut all, &mut index, previous, repeat)?;
                        }
                        17 => {
                            let repeat = 3 + bits.take(3)? as usize;
                            fill(&mut all, &mut index, 0, repeat)?;
                        }
                        _ => {
                            let repeat = 11 + bits.take(7)? as usize;
                            fill(&mut all, &mut index, 0, repeat)?;
                        }
                    }
                }
                let literal = Huffman::new(&all[..literals])?;
                let distance = Huffman::new(&all[literals..])?;
                codes(bits, out, &literal, &distance)?;
            }
            _ => return Err(Damaged),
        }
        if last == 1 {
            return Ok(());
        }
    }
}

fn fill(all: &mut [u8], index: &mut usize, value: u8, repeat: usize) -> Result<(), InflateError> {
    if *index + repeat > all.len() {
        return Err(Damaged);
    }
    all[*index..*index + repeat].fill(value);
    *index += repeat;
    Ok(())
}

fn codes(bits: &mut Bits<'_>, out: &mut Out<'_>, literal: &Huffman, distance: &Huffman) -> Result<(), InflateError> {
    loop {
        let symbol = literal.decode(bits)?;
        match symbol {
            0..=255 => {
                if out.room(1) == 0 {
                    return Err(InflateError::TooLong);
                }
                out.bytes.push(symbol as u8);
            }
            256 => return Ok(()),
            _ => {
                let index = usize::from(symbol - 257);
                if index >= 29 {
                    return Err(Damaged);
                }
                let length = usize::from(LENGTH_BASE[index]) + bits.take(u32::from(LENGTH_EXTRA[index]))? as usize;
                let code = usize::from(distance.decode(bits)?);
                if code >= 30 {
                    return Err(Damaged);
                }
                let back = usize::from(DIST_BASE[code]) + bits.take(u32::from(DIST_EXTRA[code]))? as usize;
                if back > out.bytes.len() {
                    return Err(Damaged);
                }
                let fits = out.room(length);
                let start = out.bytes.len() - back;
                for offset in 0..fits {
                    let byte = out.bytes[start + offset];
                    out.bytes.push(byte);
                }
                if fits < length {
                    return Err(InflateError::TooLong);
                }
            }
        }
    }
}

/// The two-byte header of a zlib stream.
fn header(data: &[u8]) -> Result<(), InflateError> {
    if data.len() < 2 || (u16::from(data[0]) << 8 | u16::from(data[1])) % 31 != 0 || data[0] & 0x0f != 8 {
        return Err(Damaged);
    }
    if data[1] & 0x20 != 0 {
        return Err(Damaged);
    }
    Ok(())
}

/// A zlib stream: the two-byte header, then DEFLATE data. The Adler-32
/// trailer is not checked.
pub(crate) fn inflate_zlib(data: &[u8], lenient: bool, most: usize) -> Result<Vec<u8>, InflateError> {
    header(data)?;
    inflate_raw(&data[2..], lenient, most)
}

/// inflate_zlib, lenient, of the first `most` bytes: a PNG's data may go
/// on after its last row. They go to `sink` in parts.
pub(crate) fn inflate_prefix(data: &[u8], most: usize, sink: &mut dyn FnMut(&[u8])) -> Result<(), InflateError> {
    header(data)?;
    let mut out = Out { bytes: Vec::new(), most, sent: 0, sink: Some(sink) };
    let _ = inflate_blocks(&mut Bits { data: &data[2..], pos: 0, bit: 0, bits: 0 }, &mut out);
    out.flush();
    Ok(())
}

/// Stored blocks around `data`, as a zlib stream (compression level 0).
#[cfg(test)]
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut chunks = data.chunks(65_535).peekable();
    if chunks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(chunk) = chunks.next() {
        out.push(u8::from(chunks.peek().is_none()));
        let length = chunk.len() as u16;
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&(!length).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_round_trip() {
        let data: Vec<u8> = (0..200_000u32).map(|n| (n * 7 % 251) as u8).collect();
        assert_eq!(inflate_zlib(&zlib_stored(&data), false, 1 << 20).unwrap(), data);
        assert_eq!(inflate_zlib(&zlib_stored(&[]), false, 1 << 20).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn no_more_than_the_caller_takes() {
        let stored = zlib_stored(&[7; 100_000]);
        let zeros = miniz_oxide::deflate::compress_to_vec_zlib(&vec![0; 10_000_000], 9);
        assert!(zeros.len() * RATIO > 10_000_000);
        for lenient in [false, true] {
            assert_eq!(inflate_zlib(&stored, lenient, 99_999), Err(InflateError::TooLong));
            assert_eq!(inflate_zlib(&stored, lenient, 100_000).unwrap().len(), 100_000);
            assert_eq!(inflate_zlib(&zeros, lenient, 9_999_999), Err(InflateError::TooLong));
            assert_eq!(inflate_zlib(&zeros, lenient, 10_000_000).unwrap().len(), 10_000_000);
            let prefix = |data: &[u8], most: usize| {
                let mut all = Vec::new();
                inflate_prefix(data, most, &mut |part| all.extend_from_slice(part)).unwrap();
                all
            };
            assert_eq!(prefix(&zeros, 9_999_999).len(), 9_999_999);
            assert_eq!(prefix(&stored, 70_000).len(), 70_000);
            // Matches that reach back over the parts handed on.
            let text: Vec<u8> = (0..900_000u32).map(|n| (n.wrapping_mul(n) >> 7) as u8 ^ (n % 30_011) as u8).collect();
            assert!(prefix(&super::super::deflate::zlib(&text), usize::MAX) == text);
        }
        assert_eq!((size_limit(0), limit(30_000_000), limit(1 << 30)), (1 << 31, 3_000_000_000, (1 << 32) - 1));
    }

    #[test]
    fn fixed_block() {
        // zlib.compress(b"hello hello hello hello").
        let fixed = [120, 156, 203, 72, 205, 201, 201, 87, 200, 64, 39, 1, 104, 3, 8, 177];
        assert_eq!(inflate_zlib(&fixed, false, 1 << 20).unwrap(), b"hello hello hello hello");
    }
}
