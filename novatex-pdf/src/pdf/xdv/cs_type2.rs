// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, cs_type2.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
// Changed by TeXNova between 2026-12-17 and 2026-12-18.
//! Type 2 charstrings as xdvipdfmx copies them (cs_type2.c): every
//! callsubr/callgsubr is replaced by the subroutine's contents and every
//! operand is re-encoded, so the subset needs no Subrs.

use super::cff::CffIndex;

const CS_ARG_STACK_MAX: usize = 48;
const CS_TRANS_ARRAY_MAX: usize = 32;
const CS_SUBR_NEST_MAX: i32 = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    BufferError,
    StackError,
    ParseError,
    Ok,
    SubrReturn,
    CharEnd,
}

impl Status {
    fn is_error(self) -> bool {
        matches!(self, Status::BufferError | Status::StackError | Status::ParseError)
    }
}

/// Glyph information cs_copy_charstring reports (cs_ginfo).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GlyphInfo {
    pub wx: f64,
}

/// The parser state, static variables in cs_type2.c.
struct Parser<'g> {
    status: Status,
    num_stems: i32,
    phase: i32,
    nest: i32,
    have_width: bool,
    width: f64,
    stack: Vec<f64>,
    trn_array: [f64; CS_TRANS_ARRAY_MAX],
    gsubr: Option<&'g CffIndex>,
    subr: Option<&'g CffIndex>,
}

/// What ERROR() would end in.
struct Fatal;

type Step = Result<(), Fatal>;

impl Parser<'_> {
    /// clear_stack: put all operands to `dest`.
    fn clear_stack(&mut self, dest: &mut Vec<u8>) -> Step {
        for &value in &self.stack {
            let ivalue = (value + 0.5).floor() as i32;
            if value >= 32768.0 || value <= -32769.0 {
                return Err(Fatal);
            } else if (value - f64::from(ivalue)).abs() > 3.0e-5 {
                // 16.16-bit signed fixed value.
                dest.push(255);
                let mantissa = value.floor() as i32;
                dest.push((mantissa >> 8) as u8);
                dest.push(mantissa as u8);
                let fraction = ((value - f64::from(mantissa)) * 65536.0) as i32;
                dest.push((fraction >> 8) as u8);
                dest.push(fraction as u8);
            } else if (-107..=107).contains(&ivalue) {
                dest.push((ivalue + 139) as u8);
            } else if (108..=1131).contains(&ivalue) {
                let v = 0xf700 + ivalue - 108;
                dest.push((v >> 8) as u8);
                dest.push(v as u8);
            } else if (-1131..=-108).contains(&ivalue) {
                let v = 0xfb00 - ivalue - 108;
                dest.push((v >> 8) as u8);
                dest.push(v as u8);
            } else if (-32768..=32767).contains(&ivalue) {
                dest.push(28);
                dest.push((ivalue >> 8) as u8);
                dest.push(ivalue as u8);
            } else {
                return Err(Fatal);
            }
        }
        self.stack.clear();
        Ok(())
    }

    fn take_width_if(&mut self, condition: bool) {
        if condition {
            self.have_width = true;
            self.width = self.stack[0];
        }
    }

    /// do_operator1: one-byte operators.
    fn operator1(&mut self, dest: &mut Vec<u8>, src: &[u8], pos: &mut usize) -> Step {
        let op = src[*pos];
        *pos += 1;
        let top = self.stack.len();
        match op {
            18 | 23 | 1 | 3 => {
                // hstemhm vstemhm hstem vstem
                self.take_width_if(self.phase == 0 && top % 2 == 1);
                self.num_stems += (top / 2) as i32;
                self.clear_stack(dest)?;
                dest.push(op);
                self.phase = 1;
            }
            19 | 20 => {
                // hintmask cntrmask
                if self.phase < 2 {
                    self.take_width_if(self.phase == 0 && top % 2 == 1);
                    self.num_stems += (top / 2) as i32;
                }
                self.clear_stack(dest)?;
                dest.push(op);
                if self.num_stems > 0 {
                    let masklen = ((self.num_stems + 7) / 8) as usize;
                    if src.len() < *pos + masklen {
                        self.status = Status::ParseError;
                        return Ok(());
                    }
                    dest.extend_from_slice(&src[*pos..*pos + masklen]);
                    *pos += masklen;
                }
                self.phase = 2;
            }
            21 => {
                // rmoveto
                self.take_width_if(self.phase == 0 && top % 2 == 1);
                self.clear_stack(dest)?;
                dest.push(op);
                self.phase = 2;
            }
            22 | 4 => {
                // hmoveto vmoveto
                self.take_width_if(self.phase == 0 && top % 2 == 0);
                self.clear_stack(dest)?;
                dest.push(op);
                self.phase = 2;
            }
            14 => {
                // endchar
                if top == 1 {
                    self.have_width = true;
                    self.width = self.stack[0];
                    self.clear_stack(dest)?;
                } else if top == 4 || top == 5 {
                    // "seac" character deprecated in Type 2 charstring.
                    self.status = Status::ParseError;
                    return Ok(());
                }
                dest.push(op);
                self.status = Status::CharEnd;
            }
            5 | 6 | 7 | 8 | 24 | 25 | 26 | 27 | 30 | 31 => {
                if self.phase < 2 {
                    self.status = Status::ParseError;
                    return Ok(());
                }
                self.clear_stack(dest)?;
                dest.push(op);
            }
            11 | 29 | 10 => return Err(Fatal),
            _ => self.status = Status::ParseError,
        }
        Ok(())
    }

    /// do_operator2: two-byte operators.
    fn operator2(&mut self, dest: &mut Vec<u8>, src: &[u8], pos: &mut usize) -> Step {
        *pos += 1;
        if src.len() < *pos + 1 {
            self.status = Status::ParseError;
            return Ok(());
        }
        let op = src[*pos];
        *pos += 1;
        let top = self.stack.len();
        macro_rules! need {
            ($have:expr, $want:expr) => {
                if ($have as i64) < ($want as i64) {
                    self.status = Status::StackError;
                    return Ok(());
                }
            };
        }
        match op {
            0 => {
                // dotsection
                self.status = Status::ParseError;
            }
            34..=37 => {
                if self.phase < 2 {
                    self.status = Status::ParseError;
                    return Ok(());
                }
                self.clear_stack(dest)?;
                dest.push(12);
                dest.push(op);
            }
            3 => {
                need!(top, 2);
                let b = self.stack.pop().unwrap();
                let a = self.stack.last_mut().unwrap();
                *a = if b != 0.0 && *a != 0.0 { 1.0 } else { 0.0 };
            }
            4 => {
                need!(top, 2);
                let b = self.stack.pop().unwrap();
                let a = self.stack.last_mut().unwrap();
                *a = if b != 0.0 || *a != 0.0 { 1.0 } else { 0.0 };
            }
            5 => {
                need!(top, 1);
                let a = self.stack.last_mut().unwrap();
                *a = if *a != 0.0 { 0.0 } else { 1.0 };
            }
            9 => {
                need!(top, 1);
                let a = self.stack.last_mut().unwrap();
                *a = a.abs();
            }
            10 => {
                need!(top, 2);
                let b = self.stack.pop().unwrap();
                *self.stack.last_mut().unwrap() += b;
            }
            11 => {
                need!(top, 2);
                let b = self.stack.pop().unwrap();
                *self.stack.last_mut().unwrap() -= b;
            }
            12 => {
                need!(top, 2);
                let b = self.stack.pop().unwrap();
                *self.stack.last_mut().unwrap() /= b;
            }
            14 => {
                need!(top, 1);
                *self.stack.last_mut().unwrap() *= -1.0;
            }
            15 => {
                need!(top, 2);
                let b = self.stack.pop().unwrap();
                let a = self.stack.last_mut().unwrap();
                *a = if b == *a { 1.0 } else { 0.0 };
            }
            18 => {
                need!(top, 1);
                self.stack.pop();
            }
            20 => {
                need!(top, 2);
                let idx = self.stack.pop().unwrap() as i32;
                need!(CS_TRANS_ARRAY_MAX, idx);
                let value = self.stack.pop().unwrap();
                // C writes trn_array[idx] without a lower bound check.
                if idx < 0 || idx as usize >= CS_TRANS_ARRAY_MAX {
                    return Err(Fatal);
                }
                self.trn_array[idx as usize] = value;
            }
            21 => {
                need!(top, 1);
                let idx = self.stack[top - 1] as i32;
                need!(CS_TRANS_ARRAY_MAX, idx);
                if idx < 0 || idx as usize >= CS_TRANS_ARRAY_MAX {
                    return Err(Fatal);
                }
                self.stack[top - 1] = self.trn_array[idx as usize];
            }
            22 => {
                need!(top, 4);
                let t = top - 3;
                if self.stack[t + 1] > self.stack[t + 2] {
                    self.stack[t - 1] = self.stack[t];
                }
                self.stack.truncate(t);
            }
            24 => {
                need!(top, 2);
                let b = self.stack.pop().unwrap();
                *self.stack.last_mut().unwrap() *= b;
            }
            26 => {
                need!(top, 1);
                let a = self.stack.last_mut().unwrap();
                *a = a.sqrt();
            }
            27 => {
                need!(top, 1);
                need!(CS_ARG_STACK_MAX, top + 1);
                let a = self.stack[top - 1];
                self.stack.push(a);
            }
            28 => {
                need!(top, 2);
                self.stack.swap(top - 2, top - 1);
            }
            29 => {
                need!(top, 2);
                let idx = self.stack[top - 1] as i32;
                if idx < 0 {
                    self.stack[top - 1] = self.stack[top - 2];
                } else {
                    need!(top, idx as i64 + 2);
                    self.stack[top - 1] = self.stack[top - idx as usize - 2];
                }
            }
            30 => {
                need!(top, 2);
                let j = self.stack.pop().unwrap() as i32;
                let n = self.stack.pop().unwrap() as i32;
                let top = self.stack.len();
                need!(top, n);
                if n == 0 {
                    // C divides by zero here.
                    return Err(Fatal);
                }
                // A negative N leaves the live stack as it is in C.
                if n > 0 {
                    let n = n as usize;
                    let part = &mut self.stack[top - n..];
                    if j > 0 {
                        part.rotate_right((j as usize) % n);
                    } else {
                        part.rotate_left(((-(j as i64)) as usize) % n);
                    }
                }
            }
            23 => {
                // random: pushes 1.0.
                need!(CS_ARG_STACK_MAX, top + 1);
                self.stack.push(1.0);
            }
            _ => self.status = Status::ParseError,
        }
        Ok(())
    }

    /// get_integer: integer operands.
    fn integer(&mut self, src: &[u8], pos: &mut usize) {
        let b0 = src[*pos];
        *pos += 1;
        let result: i32 = if b0 == 28 {
            if src.len() < *pos + 2 {
                self.status = Status::ParseError;
                return;
            }
            let mut r = i32::from(src[*pos]) * 256 + i32::from(src[*pos + 1]);
            if r > 0x7fff {
                r -= 0x10000;
            }
            *pos += 2;
            r
        } else if (32..=246).contains(&b0) {
            i32::from(b0) - 139
        } else if (247..=250).contains(&b0) {
            if src.len() < *pos + 1 {
                self.status = Status::ParseError;
                return;
            }
            let r = (i32::from(b0) - 247) * 256 + i32::from(src[*pos]) + 108;
            *pos += 1;
            r
        } else if (251..=254).contains(&b0) {
            if src.len() < *pos + 1 {
                self.status = Status::ParseError;
                return;
            }
            let r = -(i32::from(b0) - 251) * 256 - i32::from(src[*pos]) - 108;
            *pos += 1;
            r
        } else {
            self.status = Status::ParseError;
            return;
        };
        if CS_ARG_STACK_MAX < self.stack.len() + 1 {
            self.status = Status::StackError;
            return;
        }
        self.stack.push(f64::from(result));
    }

    /// get_fixed: a 16.16 fixed operand.
    fn fixed(&mut self, src: &[u8], pos: &mut usize) {
        *pos += 1;
        if src.len() < *pos + 4 {
            self.status = Status::ParseError;
            return;
        }
        let ivalue = i32::from(src[*pos]) * 0x100 + i32::from(src[*pos + 1]);
        let mut rvalue = f64::from(if ivalue > 0x7fff { ivalue - 0x10000 } else { ivalue });
        let ivalue = i32::from(src[*pos + 2]) * 0x100 + i32::from(src[*pos + 3]);
        rvalue += f64::from(ivalue) / 65536.0;
        if CS_ARG_STACK_MAX < self.stack.len() + 1 {
            self.status = Status::StackError;
            return;
        }
        self.stack.push(rvalue);
        *pos += 4;
    }

    /// get_subr: the biased subroutine `id` of `index`.
    fn subr<'i>(index: Option<&'i CffIndex>, id: i32) -> Result<&'i [u8], Fatal> {
        let index = index.ok_or(Fatal)?;
        let count = i32::from(index.count);
        let id = id
            + if count < 1240 {
                107
            } else if count < 33900 {
                1131
            } else {
                32768
            };
        if id > count || id < 0 {
            return Err(Fatal);
        }
        index.get(id as usize).ok_or(Fatal)
    }

    /// do_charstring.
    fn charstring(&mut self, dest: &mut Vec<u8>, src: &[u8]) -> Step {
        if self.nest > CS_SUBR_NEST_MAX {
            return Err(Fatal);
        }
        self.nest += 1;
        let mut pos = 0;
        while pos < src.len() && self.status == Status::Ok {
            let b0 = src[pos];
            if b0 == 255 {
                self.fixed(src, &mut pos);
            } else if b0 == 11 {
                self.status = Status::SubrReturn;
            } else if b0 == 29 || b0 == 10 {
                if self.stack.is_empty() {
                    self.status = Status::StackError;
                } else {
                    let id = self.stack.pop().unwrap() as i32;
                    let index = if b0 == 29 { self.gsubr } else { self.subr };
                    let subr = Self::subr(index, id)?;
                    self.charstring(dest, subr)?;
                    pos += 1;
                }
            } else if b0 == 12 {
                self.operator2(dest, src, &mut pos)?;
            } else if b0 < 32 && b0 != 28 {
                self.operator1(dest, src, &mut pos)?;
            } else {
                self.integer(src, &mut pos);
            }
        }
        if self.status == Status::SubrReturn {
            self.status = Status::Ok;
        } else if self.status.is_error() {
            return Err(Fatal);
        }
        self.nest -= 1;
        Ok(())
    }
}

/// cs_copy_charstring: appends the subroutine-free copy of `src` to
/// `dest`; None where xdvipdfmx stops with an error.
pub(crate) fn copy_charstring(
    dest: &mut Vec<u8>,
    src: &[u8],
    gsubr: Option<&CffIndex>,
    subr: Option<&CffIndex>,
    default_width: f64,
    nominal_width: f64,
) -> Option<GlyphInfo> {
    let mut parser = Parser {
        status: Status::Ok,
        num_stems: 0,
        phase: 0,
        nest: 0,
        have_width: false,
        width: 0.0,
        stack: Vec::with_capacity(CS_ARG_STACK_MAX),
        trn_array: [0.0; CS_TRANS_ARRAY_MAX],
        gsubr,
        subr,
    };
    parser.charstring(dest, src).ok()?;
    Some(GlyphInfo { wx: if parser.have_width { nominal_width + parser.width } else { default_width } })
}
