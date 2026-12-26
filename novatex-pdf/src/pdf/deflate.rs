// SPDX-License-Identifier: GPL-2.0-or-later
//! A small zlib (RFC 1950/1951) compressor for /FlateDecode font
//! programs: greedy LZ77 over a 32 KB window with hash chains, coded with
//! the fixed Huffman tables. Font programs are compressed once and cached,
//! so speed matters less than having no dependency.

const WINDOW: usize = 32 * 1024;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const MAX_CHAIN: usize = 48;
const HASH_BITS: u32 = 15;

struct Bits {
    out: Vec<u8>,
    buffer: u64,
    count: u32,
}

impl Bits {
    /// Writes `count` bits of `value`, least significant first.
    fn put(&mut self, value: u32, count: u32) {
        self.buffer |= u64::from(value) << self.count;
        self.count += count;
        while self.count >= 8 {
            self.out.push(self.buffer as u8);
            self.buffer >>= 8;
            self.count -= 8;
        }
    }

    /// A Huffman code, which deflate stores most significant bit first.
    fn code(&mut self, code: u32, length: u32) {
        let reversed = code.reverse_bits() >> (32 - length);
        self.put(reversed, length);
    }

    fn literal(&mut self, symbol: u32) {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(0xc0 + symbol - 280, 8),
        }
    }
}

const LENGTH_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193,
    12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

fn hash(data: &[u8], at: usize) -> usize {
    let value = u32::from(data[at]) << 16 | u32::from(data[at + 1]) << 8 | u32::from(data[at + 2]);
    (value.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize
}

/// `data` as a zlib stream.
pub(crate) fn zlib(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits { out: vec![0x78, 0x01], buffer: 0, count: 0 };
    // One final block with fixed codes.
    bits.put(1, 1);
    bits.put(1, 2);
    let mut head = vec![usize::MAX; 1 << HASH_BITS];
    let mut previous = vec![usize::MAX; WINDOW];
    let insert = |head: &mut Vec<usize>, previous: &mut Vec<usize>, at: usize| {
        if at + MIN_MATCH <= data.len() {
            let slot = hash(data, at);
            previous[at % WINDOW] = head[slot];
            head[slot] = at;
        }
    };
    let mut at = 0;
    while at < data.len() {
        let mut best = (0, 0);
        if at + MIN_MATCH <= data.len() {
            let mut candidate = head[hash(data, at)];
            let limit = (data.len() - at).min(MAX_MATCH);
            let mut chain = 0;
            while candidate != usize::MAX && at - candidate <= WINDOW && chain < MAX_CHAIN {
                if data[candidate + best.0.min(limit - 1)] == data[at + best.0.min(limit - 1)] {
                    let length = data[candidate..].iter().zip(&data[at..at + limit]).take_while(|(a, b)| a == b).count();
                    if length > best.0 {
                        best = (length, at - candidate);
                        if length == limit {
                            break;
                        }
                    }
                }
                let next = previous[candidate % WINDOW];
                if next == usize::MAX || next >= candidate {
                    break;
                }
                candidate = next;
                chain += 1;
            }
        }
        if best.0 >= MIN_MATCH {
            let (length, distance) = best;
            let code = LENGTH_BASE.iter().rposition(|&base| usize::from(base) <= length).unwrap();
            bits.literal(257 + code as u32);
            bits.put((length - usize::from(LENGTH_BASE[code])) as u32, u32::from(LENGTH_EXTRA[code]));
            let code = DISTANCE_BASE.iter().rposition(|&base| usize::from(base) <= distance).unwrap();
            bits.code(code as u32, 5);
            bits.put((distance - usize::from(DISTANCE_BASE[code])) as u32, u32::from(DISTANCE_EXTRA[code]));
            for position in at..at + length {
                insert(&mut head, &mut previous, position);
            }
            at += length;
        } else {
            bits.literal(u32::from(data[at]));
            insert(&mut head, &mut previous, at);
            at += 1;
        }
    }
    bits.literal(256);
    if bits.count > 0 {
        bits.put(0, 8 - bits.count);
    }
    let (mut a, mut b) = (1_u32, 0_u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    bits.out.extend_from_slice(&(b << 16 | a).to_be_bytes());
    bits.out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_inflate() {
        let mut text = Vec::new();
        for index in 0..20_000_u32 {
            text.extend_from_slice(format!("/uni{:04X} {} RD ", index % 700, index.wrapping_mul(2_654_435_761) % 97).as_bytes());
            text.push((index.wrapping_mul(40503) >> 7) as u8);
        }
        for data in [&b""[..], b"a", b"abcabcabcabcabc", &text] {
            let packed = zlib(data);
            assert_eq!(super::super::inflate::inflate_zlib(&packed, false, 1 << 30).unwrap(), data);
        }
        assert!(zlib(&text).len() < text.len() / 2);
    }
}
