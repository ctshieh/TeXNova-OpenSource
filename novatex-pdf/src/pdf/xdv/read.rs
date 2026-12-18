//! An XDV file as pages of operations, to check the backend against
//! xdvipdfmx on xelatex's own output.

use std::sync::Arc;

use super::dev::sqxfw;
use super::doc::{MapRecord, NativeFace, Op, TfmFace};

pub(crate) struct Xdv<'a> {
    pub num: u32,
    pub den: u32,
    /// The preamble's \mag.
    pub mag: u32,
    pub tfm: Vec<TfmFace>,
    pub native: Vec<NativeFace>,
    pub pages: Vec<Vec<Op<'a>>>,
}

pub(crate) type TfmLookup<'r> = dyn Fn(&str, i32) -> Option<(Arc<[i32; 256]>, Option<MapRecord>)> + 'r;
pub(crate) type FileLookup<'r> = dyn Fn(&str) -> Option<Arc<[u8]>> + 'r;

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let slice = self.data.get(self.at..self.at + n)?;
        self.at += n;
        Some(slice)
    }
    fn unsigned(&mut self, n: usize) -> Option<u32> {
        Some(self.bytes(n)?.iter().fold(0u32, |acc, &b| (acc << 8) | u32::from(b)))
    }
    fn signed(&mut self, n: usize) -> Option<i32> {
        let value = self.unsigned(n)?;
        let shift = 32 - 8 * n as u32;
        Some(((value << shift) as i32) >> shift)
    }
}

pub(crate) fn read<'a>(data: &'a [u8], tfm_lookup: &TfmLookup<'_>, file: &FileLookup<'_>) -> Option<Xdv<'a>> {
    let mut c = Cursor { data, at: 0 };
    if c.unsigned(1)? != 247 {
        return None;
    }
    c.unsigned(1)?;
    let num = c.unsigned(4)?;
    let den = c.unsigned(4)?;
    let mag = c.unsigned(4)?;
    let k = c.unsigned(1)? as usize;
    c.bytes(k)?;
    let mut xdv = Xdv { num, den, mag, tfm: Vec::new(), native: Vec::new(), pages: Vec::new() };
    // TeX font number -> (native?, index).
    let mut numbers: Vec<(i32, bool, usize)> = Vec::new();
    let mut ops: Vec<Op<'a>> = Vec::new();
    let (mut h, mut v, mut w, mut x, mut y, mut z) = (0i32, 0i32, 0i32, 0i32, 0i32, 0i32);
    let mut stack = Vec::new();
    let mut font: Option<(bool, usize)> = None;
    loop {
        let op = c.unsigned(1)? as u8;
        match op {
            0..=127 | 128..=131 => {
                let code = if op < 128 { u32::from(op) } else { c.unsigned(usize::from(op - 127))? };
                let (_, index) = font?;
                let face = &xdv.tfm[index];
                ops.push(Op::Char { h, v, font: index, code: code as u8 });
                h += sqxfw(face.size, face.fix_widths[(code & 0xff) as usize]);
            }
            132 | 137 => {
                let height = c.signed(4)?;
                let width = c.signed(4)?;
                ops.push(Op::Rule { h, v, width, height });
                if op == 132 {
                    h += width;
                }
            }
            133..=136 => {
                let code = c.unsigned(usize::from(op - 132))?;
                let (_, index) = font?;
                ops.push(Op::Char { h, v, font: index, code: code as u8 });
            }
            138 => {}
            139 => {
                c.bytes(44)?;
                (h, v, w, x, y, z) = (0, 0, 0, 0, 0, 0);
                stack.clear();
                ops.clear();
            }
            140 => xdv.pages.push(std::mem::take(&mut ops)),
            141 => stack.push((h, v, w, x, y, z)),
            142 => (h, v, w, x, y, z) = stack.pop()?,
            143..=146 => h += c.signed(usize::from(op - 142))?,
            147 => h += w,
            148..=151 => {
                w = c.signed(usize::from(op - 147))?;
                h += w;
            }
            152 => h += x,
            153..=156 => {
                x = c.signed(usize::from(op - 152))?;
                h += x;
            }
            157..=160 => v += c.signed(usize::from(op - 156))?,
            161 => v += y,
            162..=165 => {
                y = c.signed(usize::from(op - 161))?;
                v += y;
            }
            166 => v += z,
            167..=170 => {
                z = c.signed(usize::from(op - 166))?;
                v += z;
            }
            171..=234 | 235..=238 => {
                let number = if op <= 234 {
                    i32::from(op - 171)
                } else if op == 238 {
                    c.signed(4)?
                } else {
                    c.unsigned(usize::from(op - 234))? as i32
                };
                font = numbers.iter().find(|entry| entry.0 == number).map(|entry| (entry.1, entry.2));
            }
            239..=242 => {
                let length = c.unsigned(usize::from(op - 238))? as usize;
                let text = c.bytes(length)?;
                ops.push(Op::Special { h, v, text });
            }
            243..=246 => {
                let number = if op == 246 { c.signed(4)? } else { c.unsigned(usize::from(op - 242))? as i32 };
                c.bytes(4)?;
                let size = c.signed(4)?;
                c.bytes(4)?;
                let a = c.unsigned(1)? as usize;
                let l = c.unsigned(1)? as usize;
                let name = String::from_utf8_lossy(c.bytes(a + l)?).into_owned();
                if numbers.iter().all(|entry| entry.0 != number) {
                    let Some((fix_widths, map)) = tfm_lookup(&name, size) else {
                        eprintln!("xdv: no TFM {name}");
                        return None;
                    };
                    xdv.tfm.push(TfmFace { name, size, fix_widths, map });
                    numbers.push((number, false, xdv.tfm.len() - 1));
                }
            }
            248 => break,
            252 => {
                let number = c.signed(4)?;
                let size = c.signed(4)?;
                let flags = c.unsigned(2)?;
                let length = c.unsigned(1)? as usize;
                let path = String::from_utf8_lossy(c.bytes(length)?).into_owned();
                let index = c.unsigned(4)?;
                let rgba = if flags & 0x0200 != 0 { Some(c.unsigned(4)?) } else { None };
                let extend = if flags & 0x1000 != 0 { c.signed(4)? } else { 0x10000 };
                let slant = if flags & 0x2000 != 0 { c.signed(4)? } else { 0 };
                let embolden = if flags & 0x4000 != 0 { c.signed(4)? } else { 0 };
                if numbers.iter().all(|entry| entry.0 != number) {
                    let Some(data) = file(&path) else {
                        eprintln!("xdv: no font file {path}");
                        return None;
                    };
                    xdv.native.push(NativeFace { path, index, data, size, vertical: flags & 0x0100 != 0, rgba, extend, slant, embolden });
                    numbers.push((number, true, xdv.native.len() - 1));
                }
            }
            253 | 254 => {
                if op == 254 {
                    let n = c.unsigned(2)? as usize;
                    c.bytes(2 * n)?;
                }
                let width = c.signed(4)?;
                let n = c.unsigned(2)? as usize;
                let mut positions = Vec::with_capacity(n);
                for _ in 0..n {
                    positions.push((c.signed(4)?, c.signed(4)?));
                }
                let mut glyphs = Vec::with_capacity(n);
                for &(gx, gy) in &positions {
                    glyphs.push((gx, gy, c.unsigned(2)? as u16));
                }
                let (_, index) = font?;
                ops.push(Op::Glyphs { h, v, font: index, glyphs });
                h += width;
            }
            _ => {
                eprintln!("xdv: opcode {op} at {}", c.at - 1);
                return None;
            }
        }
    }
    Some(xdv)
}
