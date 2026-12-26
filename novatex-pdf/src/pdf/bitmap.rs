// SPDX-License-Identifier: GPL-2.0-or-later
//
// Written in Rust; what it reads or writes follows these files:
//   pdfTeX, writet3.c:
//     Copyright 1996-2019 Han The Thanh, <thanh@pdftex.org>
//   dvipdfmx, pkfont.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-23 and 2026-12-24.
//! NTPF 1.6 BITMAP_FONT: a font drawn from the bitmaps of its PK file, as
//! a Type 3 font. The dictionaries are laid out as pdfTeX's (writet3.c)
//! and the XDV driver's (pkfont.c), measured on TeX Live 2026.

use std::sync::Arc;

/// Pixels per inch at the font's size.
pub(crate) const DPI: std::ops::RangeInclusive<u32> = 72..=8000;
/// A glyph's most columns and rows (a PK file's are 16-bit).
const MAX_SIDE: u32 = 32_767;
/// The farthest a bitmap lies from its reference point.
const MAX_OFFSET: i32 = 1 << 20;

#[derive(Debug)]
pub(crate) struct BitmapFont {
    pub(crate) dpi: u32,
    /// In the order sent, the PK file's.
    glyphs: Vec<BitmapGlyph>,
    data: Arc<[u8]>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BitmapGlyph {
    code: u8,
    pub(crate) width: i32,
    pub(crate) height: i32,
    /// The leftmost pixel's column and the uppermost pixel's row from the
    /// reference point, right and up.
    pub(crate) left: i32,
    pub(crate) top: i32,
    /// Where its rows start in the blob.
    at: usize,
}

impl BitmapGlyph {
    fn row_bytes(&self) -> usize {
        self.width as usize / 8 + usize::from(self.width % 8 != 0)
    }
}

/// The blob's little-endian integers.
struct Cursor<'b> {
    bytes: &'b [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let end = self.at + N;
        let bytes = self.bytes.get(self.at..end).ok_or("the bitmaps end early")?;
        self.at = end;
        Ok(bytes.try_into().unwrap())
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.take().map(u32::from_le_bytes)
    }
}

impl BitmapFont {
    /// Reads the blob: `list<glyph>`, each glyph a code, width, height,
    /// left, top and rows. Nothing is copied from it.
    pub(crate) fn parse(data: Arc<[u8]>, dpi: u32) -> Result<Self, String> {
        if !DPI.contains(&dpi) {
            return Err(format!("{dpi} dpi is out of range"));
        }
        let mut r = Cursor { bytes: &data, at: 0 };
        let count = r.u32()?;
        if count > 256 {
            return Err(format!("{count} glyphs"));
        }
        let mut glyphs: Vec<BitmapGlyph> = Vec::with_capacity(count as usize);
        // mathx10's PK file has a character twice; both drivers draw the
        // last one.
        let mut seen = [None; 256];
        for _ in 0..count {
            let [code] = r.take::<1>()?;
            let (width, height) = (r.u32()?, r.u32()?);
            let (left, top) = (r.u32()? as i32, r.u32()? as i32);
            if width > MAX_SIDE || height > MAX_SIDE || (width == 0) != (height == 0) {
                return Err(format!("character {code} is {width} by {height}"));
            }
            if !(-MAX_OFFSET..=MAX_OFFSET).contains(&left) || !(-MAX_OFFSET..=MAX_OFFSET).contains(&top) {
                return Err(format!("character {code} is offset by {left} and {top}"));
            }
            let glyph = BitmapGlyph { code, width: width as i32, height: height as i32, left, top, at: r.at };
            // At most 4096 · 32767 bytes: no overflow.
            let end = r.at + glyph.row_bytes() * height as usize;
            if end > data.len() {
                return Err("the bitmaps end early".to_owned());
            }
            r.at = end;
            seen[usize::from(code)] = Some(glyph.at);
            glyphs.push(glyph);
        }
        glyphs.retain(|glyph| seen[usize::from(glyph.code)] == Some(glyph.at));
        if r.at != data.len() {
            return Err("bytes after the last bitmap".to_owned());
        }
        Ok(Self { dpi, glyphs, data })
    }

    /// The blob's length: what the font can add to a PDF.
    pub(crate) fn len(&self) -> usize {
        self.data.len()
    }

    /// Whether both draw the same: one dictionary can show both.
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.dpi == other.dpi && (Arc::ptr_eq(&self.data, &other.data) || self.data == other.data)
    }

    /// It has the character, which can be an empty one.
    pub(crate) fn has(&self, code: u8) -> bool {
        self.glyphs.iter().any(|glyph| glyph.code == code)
    }

    /// The characters `used`, in the order sent; then those without a
    /// bitmap, by code.
    pub(crate) fn used<'s>(&'s self, used: &'s [bool; 256]) -> impl Iterator<Item = (u8, Option<BitmapGlyph>)> + 's {
        let missing = move |code: &u8| used[usize::from(*code)] && !self.has(*code);
        let drawn = |glyph: &BitmapGlyph| (glyph.code, Some(*glyph).filter(|glyph| glyph.width > 0));
        self.glyphs.iter().filter(|glyph| used[usize::from(glyph.code)]).map(drawn).chain((0..=255u8).filter(missing).map(|code| (code, None)))
    }

    /// A glyph's rows, 1 for ink (0 when `inverted`); a row's spare bits
    /// are cleared, or set when inverted.
    pub(crate) fn rows(&self, glyph: &BitmapGlyph, inverted: bool) -> Vec<u8> {
        let row = glyph.row_bytes();
        let mut out = self.data[glyph.at..glyph.at + row * glyph.height as usize].to_vec();
        let spare = 0xFFu8.checked_shl((8 - glyph.width as u32 % 8) % 8).unwrap_or(0xFF);
        for (index, byte) in out.iter_mut().enumerate() {
            if index % row == row - 1 {
                *byte &= spare;
            }
            if inverted {
                *byte = !*byte;
            }
        }
        out
    }

    /// The size of a pixel in the font's own unit, its size of `size` sp.
    /// 72.27 is the nearest `float`, a little less, as pdfTeX rounds
    /// 0.012045 (10pt at 600 dpi) down.
    pub(crate) fn pixel(&self, size: i32) -> f64 {
        f64::from(72.27f32) * 65536.0 / (f64::from(self.dpi) * f64::from(size))
    }
}
