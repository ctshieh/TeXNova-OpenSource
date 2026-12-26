// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, pst.c, pst_obj.c, dpxutil.h:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, dpxutil.c:
//     Copyright (C) 2002-2023 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-24.
//! The PostScript tokenizer of dvipdfmx (pst.c, pst_obj.c), as far as
//! t1_load.c uses it.
//!
//! The C parser works on a NUL-terminated buffer and peeks at `*end`; here
//! a read at or past the end yields 0, which gives the same behaviour.

/// A PostScript token (pst_obj).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Tok {
    Null,
    Bool(bool),
    Int(i32),
    Real(f64),
    Str(Vec<u8>),
    Name(Vec<u8>),
    Mark,
    /// PST_TYPE_UNKNOWN: operators and anything else, as raw text.
    Unknown(Vec<u8>),
}

impl Tok {
    /// MATCH_OP: an unknown-type token spelling `op`.
    pub fn is_op(&self, op: &str) -> bool {
        matches!(self, Tok::Unknown(text) if text == op.as_bytes())
    }

    /// PST_INTEGERTYPE with pst_getIV.
    pub fn int(&self) -> Option<i32> {
        match self {
            Tok::Int(value) => Some(*value),
            _ => None,
        }
    }

    /// PST_NUMBERTYPE with pst_getRV.
    pub fn number(&self) -> Option<f64> {
        match self {
            Tok::Int(value) => Some(f64::from(*value)),
            Tok::Real(value) => Some(*value),
            _ => None,
        }
    }

    /// pst_getSV, read back as a C string (up to the first NUL). None where
    /// the C returns NULL (an empty unknown token) or has no string value.
    pub fn sv(&self) -> Option<Vec<u8>> {
        let bytes = match self {
            Tok::Name(name) => name.clone(),
            Tok::Str(bytes) => bytes.clone(),
            Tok::Unknown(text) if text.is_empty() => return None,
            Tok::Unknown(text) => text.clone(),
            Tok::Int(value) => value.to_string().into_bytes(),
            Tok::Bool(value) => (if *value { "true" } else { "false" }).as_bytes().to_vec(),
            Tok::Real(value) => format!("{value}").into_bytes(),
            Tok::Null | Tok::Mark => return None,
        };
        Some(cstr(bytes))
    }
}

/// Cuts a byte string at its first NUL, as C string functions see it.
pub(super) fn cstr(mut bytes: Vec<u8>) -> Vec<u8> {
    if let Some(nul) = bytes.iter().position(|&byte| byte == 0) {
        bytes.truncate(nul);
    }
    bytes
}

fn at(buf: &[u8], pos: usize) -> u8 {
    buf.get(pos).copied().unwrap_or(0)
}

/// is_space (dpxutil.h).
pub(super) fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | 0x0c | b'\r' | b'\n' | 0)
}

/// is_delim (dpxutil.h).
fn is_delim(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'/' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'%')
}

/// PST_TOKEN_END.
fn token_end(buf: &[u8], pos: usize) -> bool {
    pos >= buf.len() || is_delim(buf[pos]) || is_space(buf[pos])
}

/// xtoi (dpxutil.c).
fn xtoi(c: u8) -> i32 {
    match c {
        b'0'..=b'9' => i32::from(c - b'0'),
        b'a'..=b'f' => i32::from(c - b'a') + 10,
        b'A'..=b'F' => i32::from(c - b'A') + 10,
        _ => -1,
    }
}

/// skip_white_spaces (dpxutil.c).
fn skip_white_spaces(buf: &[u8], pos: &mut usize) {
    while *pos < buf.len() && is_space(buf[*pos]) {
        *pos += 1;
    }
}

/// skip_line (pst.c).
fn skip_line(buf: &[u8], pos: &mut usize) {
    while *pos < buf.len() && buf[*pos] != b'\n' && buf[*pos] != b'\r' {
        *pos += 1;
    }
    if *pos < buf.len() && buf[*pos] == b'\r' {
        *pos += 1;
    }
    if *pos < buf.len() && buf[*pos] == b'\n' {
        *pos += 1;
    }
}

/// skip_comments (pst.c).
fn skip_comments(buf: &[u8], pos: &mut usize) {
    while *pos < buf.len() && buf[*pos] == b'%' {
        skip_line(buf, pos);
        skip_white_spaces(buf, pos);
    }
}

/// pst_get_token: the next token of `buf` from `*pos`, or None at the end.
pub(super) fn get_token(buf: &[u8], pos: &mut usize) -> Result<Option<Tok>, String> {
    skip_white_spaces(buf, pos);
    skip_comments(buf, pos);
    if *pos >= buf.len() {
        return Ok(None);
    }
    let c = buf[*pos];
    let mut obj = None;
    match c {
        b'/' => obj = Some(parse_name(buf, pos)),
        b'[' | b'{' => {
            *pos += 1;
            obj = Some(Tok::Mark);
        }
        b'<' => {
            if *pos + 1 >= buf.len() {
                return Ok(None);
            }
            let c = buf[*pos + 1];
            if c == b'<' {
                *pos += 2;
                obj = Some(Tok::Mark);
            } else if c.is_ascii_hexdigit() || c == b'~' {
                obj = parse_string(buf, pos)?;
            }
        }
        b'(' => obj = parse_string(buf, pos)?,
        b'>' => {
            if *pos + 1 >= buf.len() || buf[*pos + 1] != b'>' {
                return Err("Unexpected end of ASCII hex string marker.".into());
            }
            *pos += 2;
            obj = Some(Tok::Unknown(b">>".to_vec()));
        }
        b']' | b'}' => {
            *pos += 1;
            obj = Some(Tok::Unknown(vec![c]));
        }
        _ => {
            if c == b't' || c == b'f' {
                obj = parse_boolean(buf, pos);
            } else if c == b'n' {
                obj = parse_null(buf, pos);
            } else if c == b'+' || c == b'-' || c.is_ascii_digit() || c == b'.' {
                obj = parse_number(buf, pos);
            }
        }
    }
    Ok(Some(match obj {
        Some(obj) => obj,
        None => parse_any(buf, pos),
    }))
}

/// pst_parse_any. The C does not advance on a lone delimiter such as `)`
/// and its callers then loop forever; this steps over it instead.
fn parse_any(buf: &[u8], pos: &mut usize) -> Tok {
    let start = *pos;
    let mut cur = *pos;
    while cur < buf.len() && !token_end(buf, cur) {
        cur += 1;
    }
    if cur == start {
        *pos += 1;
        return Tok::Unknown(Vec::new());
    }
    *pos = cur;
    Tok::Unknown(buf[start..cur].to_vec())
}

/// pst_parse_boolean.
fn parse_boolean(buf: &[u8], pos: &mut usize) -> Option<Tok> {
    let p = *pos;
    if p + 4 <= buf.len() && &buf[p..p + 4] == b"true" && token_end(buf, p + 4) {
        *pos = p + 4;
        Some(Tok::Bool(true))
    } else if p + 5 <= buf.len() && &buf[p..p + 5] == b"false" && token_end(buf, p + 5) {
        *pos = p + 5;
        Some(Tok::Bool(false))
    } else {
        None
    }
}

/// pst_parse_null.
fn parse_null(buf: &[u8], pos: &mut usize) -> Option<Tok> {
    let p = *pos;
    if p + 4 <= buf.len() && &buf[p..p + 4] == b"null" && token_end(buf, p + 4) {
        *pos = p + 4;
        Some(Tok::Null)
    } else {
        None
    }
}

/// strtol(s, &end, base) on the NUL-terminated buffer: (value, end,
/// overflowed).
fn strtol(buf: &[u8], start: usize, base: u32) -> (i64, usize, bool) {
    let mut cur = start;
    while matches!(at(buf, cur), b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        cur += 1;
    }
    let negative = match at(buf, cur) {
        b'-' => {
            cur += 1;
            true
        }
        b'+' => {
            cur += 1;
            false
        }
        _ => false,
    };
    let digits = cur;
    let mut value: i128 = 0;
    let mut overflow = false;
    while let Some(digit) = (at(buf, cur) as char).to_digit(base) {
        value = value * i128::from(base) + i128::from(digit);
        if value > i128::from(i64::MAX) + 1 {
            overflow = true;
            value = i128::from(i64::MAX) + 1;
        }
        cur += 1;
    }
    if cur == digits {
        return (0, start, false);
    }
    let signed = if negative { -value } else { value };
    if signed > i128::from(i64::MAX) {
        (i64::MAX, cur, true)
    } else if signed < i128::from(i64::MIN) {
        (i64::MIN, cur, true)
    } else {
        (signed as i64, cur, overflow && signed != i128::from(i64::MIN))
    }
}

/// strtod(s, &end) for decimal input (the only form reachable from
/// pst_parse_number): (value, end).
fn strtod(buf: &[u8], start: usize) -> (f64, usize) {
    let mut cur = start;
    while matches!(at(buf, cur), b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        cur += 1;
    }
    let begin = cur;
    if matches!(at(buf, cur), b'+' | b'-') {
        cur += 1;
    }
    let mut mantissa_digits = 0;
    while at(buf, cur).is_ascii_digit() {
        cur += 1;
        mantissa_digits += 1;
    }
    if at(buf, cur) == b'.' {
        cur += 1;
        while at(buf, cur).is_ascii_digit() {
            cur += 1;
            mantissa_digits += 1;
        }
    }
    if mantissa_digits == 0 {
        return (0.0, start);
    }
    if matches!(at(buf, cur), b'e' | b'E') {
        let mut exp = cur + 1;
        if matches!(at(buf, exp), b'+' | b'-') {
            exp += 1;
        }
        if at(buf, exp).is_ascii_digit() {
            while at(buf, exp).is_ascii_digit() {
                exp += 1;
            }
            cur = exp;
        }
    }
    let text = String::from_utf8_lossy(&buf[begin..cur]).into_owned();
    let text = text.strip_prefix('+').unwrap_or(&text);
    let text = if text.starts_with('.') {
        format!("0{text}")
    } else if let Some(rest) = text.strip_prefix("-.") {
        format!("-0.{rest}")
    } else {
        text.to_string()
    };
    (text.parse::<f64>().unwrap_or(0.0), cur)
}

/// pst_parse_number.
fn parse_number(buf: &[u8], pos: &mut usize) -> Option<Tok> {
    let start = *pos;
    let (lval, cur, overflow) = strtol(buf, start, 10);
    let lval = lval as i32; // the C stores the long into an int
    let next = at(buf, cur);
    if overflow || next == b'.' || next == b'e' || next == b'E' {
        let (dval, cur) = strtod(buf, start);
        if token_end(buf, cur) {
            *pos = cur;
            return Some(Tok::Real(dval));
        }
    } else if cur != start && token_end(buf, cur) {
        *pos = cur;
        return Some(Tok::Int(lval));
    } else if (2..=36).contains(&lval) && next == b'#' && at(buf, cur + 1).is_ascii_alphanumeric() {
        let cur = cur + 1;
        if lval != 16 || (at(buf, cur + 1) != b'x' && at(buf, cur + 1) != b'X') {
            let (value, cur, overflow) = strtol(buf, cur, lval as u32);
            if !overflow && token_end(buf, cur) {
                *pos = cur;
                return Some(Tok::Int(value as i32));
            }
        }
    }
    None
}

/// getxpair (pst_obj.c).
fn getxpair(buf: &[u8], cur: &mut usize) -> i32 {
    let hi = xtoi(at(buf, *cur));
    if hi < 0 {
        return hi;
    }
    *cur += 1;
    let lo = xtoi(at(buf, *cur));
    if lo < 0 {
        return lo;
    }
    *cur += 1;
    (hi << 4) | lo
}

const PST_NAME_LEN_MAX: usize = 127;

/// pst_parse_name.
fn parse_name(buf: &[u8], pos: &mut usize) -> Tok {
    let mut cur = *pos + 1;
    let mut name = Vec::new();
    let mut len = 0;
    while !token_end(buf, cur) {
        let mut c = buf[cur];
        cur += 1;
        if c == b'#' {
            if cur + 2 >= buf.len() {
                break;
            }
            let val = getxpair(buf, &mut cur);
            if val <= 0 {
                continue;
            }
            c = val as u8;
        }
        if len < PST_NAME_LEN_MAX {
            name.push(c);
        }
        len += 1;
    }
    *pos = cur;
    Tok::Name(cstr(name))
}

/// pst_parse_string.
fn parse_string(buf: &[u8], pos: &mut usize) -> Result<Option<Tok>, String> {
    if *pos + 2 >= buf.len() {
        Ok(None)
    } else if buf[*pos] == b'(' {
        parse_literal(buf, pos).map(|s| Some(Tok::Str(s))).ok_or_else(|| "Broken PostScript string.".to_string())
    } else if buf[*pos] == b'<' && buf[*pos + 1] == b'~' {
        Err("ASCII85 string not supported yet.".into())
    } else if buf[*pos] == b'<' {
        parse_hex(buf, pos).map(|s| Some(Tok::Str(s))).ok_or_else(|| "Broken PostScript hex string.".to_string())
    } else {
        Ok(None)
    }
}

/// ostrtouc: (value, valid).
fn ostrtouc(buf: &[u8], pos: &mut usize) -> (u8, bool) {
    let start = *pos;
    let mut cur = start;
    let mut val: u32 = 0;
    while cur < buf.len() && cur < start + 3 && (b'0'..=b'7').contains(&buf[cur]) {
        val = (val << 3) | u32::from(buf[cur] - b'0');
        cur += 1;
    }
    let valid = !(val > 255 || cur == start);
    *pos = cur;
    (val as u8, valid)
}

/// esctouc: (value, valid).
fn esctouc(buf: &[u8], pos: &mut usize) -> (u8, bool) {
    let escaped = at(buf, *pos);
    match escaped {
        b'\\' | b')' | b'(' => {
            *pos += 1;
            (escaped, true)
        }
        b'n' => {
            *pos += 1;
            (b'\n', true)
        }
        b'r' => {
            *pos += 1;
            (b'\r', true)
        }
        b't' => {
            *pos += 1;
            (b'\t', true)
        }
        b'b' => {
            *pos += 1;
            (0x08, true)
        }
        b'f' => {
            *pos += 1;
            (0x0c, true)
        }
        b'\r' => {
            *pos += if *pos + 1 < buf.len() && buf[*pos + 1] == b'\n' { 2 } else { 1 };
            (0, false)
        }
        b'\n' => {
            *pos += 1;
            (0, false)
        }
        _ => ostrtouc(buf, pos),
    }
}

/// pst_string_parse_literal, of any length: some fonts have their licence
/// as /Notice. (xdvipdfmx ends at one of 32767 bytes.)
fn parse_literal(buf: &[u8], pos: &mut usize) -> Option<Vec<u8>> {
    let mut cur = *pos;
    if cur + 2 > buf.len() || buf[cur] != b'(' {
        return None;
    }
    cur += 1;
    let mut out = Vec::new();
    let mut balance = 1;
    let mut c = 0;
    while cur < buf.len() && balance > 0 {
        c = buf[cur];
        cur += 1;
        match c {
            b'\\' => {
                let (unescaped, valid) = esctouc(buf, &mut cur);
                if valid {
                    out.push(unescaped);
                }
            }
            b'(' => {
                balance += 1;
                out.push(b'(');
            }
            b')' => {
                balance -= 1;
                if balance > 0 {
                    out.push(b')');
                }
            }
            b'\r' => {
                if cur < buf.len() && buf[cur] == b'\n' {
                    cur += 1;
                }
                out.push(b'\n');
            }
            _ => out.push(c),
        }
    }
    if c != b')' {
        return None;
    }
    *pos = cur;
    Some(out)
}

/// pst_string_parse_hex.
fn parse_hex(buf: &[u8], pos: &mut usize) -> Option<Vec<u8>> {
    let mut cur = *pos;
    if cur + 2 > buf.len() || buf[cur] != b'<' || buf[cur + 1] == b'<' {
        return None;
    }
    cur += 1;
    let mut out = Vec::new();
    while cur < buf.len() {
        skip_white_spaces(buf, &mut cur);
        if at(buf, cur) == b'>' {
            break;
        }
        let mut hi = xtoi(at(buf, cur));
        cur += 1;
        if hi < 0 {
            hi = 0;
        }
        skip_white_spaces(buf, &mut cur);
        if at(buf, cur) == b'>' {
            break;
        }
        let mut lo = if cur < buf.len() {
            cur += 1;
            xtoi(buf[cur - 1])
        } else {
            0
        };
        if lo < 0 {
            lo = 0;
        }
        out.push(((hi << 4) | lo) as u8);
    }
    let close = at(buf, cur);
    cur += 1;
    if close != b'>' {
        return None;
    }
    *pos = cur;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(text: &str) -> Vec<Tok> {
        let buf = text.as_bytes();
        let mut pos = 0;
        let mut out = Vec::new();
        while let Some(tok) = get_token(buf, &mut pos).unwrap() {
            out.push(tok);
        }
        out
    }

    #[test]
    fn tokenizes_type1_header() {
        let toks = tokens("/FontBBox{-32 -250 1048 750}readonly def /ItalicAngle -14.04 def % c\n(a(b)c) <414> -| .5 -.5 8#17");
        assert_eq!(toks[0], Tok::Name(b"FontBBox".to_vec()));
        assert_eq!(toks[1], Tok::Mark);
        assert_eq!(toks[2], Tok::Int(-32));
        assert_eq!(toks[5], Tok::Int(750));
        assert_eq!(toks[6], Tok::Unknown(b"}".to_vec()));
        assert_eq!(toks[7], Tok::Unknown(b"readonly".to_vec()));
        assert_eq!(toks[10], Tok::Real(-14.04));
        assert_eq!(toks[12], Tok::Str(b"a(b)c".to_vec()));
        assert_eq!(toks[13], Tok::Str(vec![0x41])); // the C drops an odd final digit
        assert_eq!(toks[14], Tok::Unknown(b"-|".to_vec()));
        assert_eq!(toks[15], Tok::Real(0.5));
        assert_eq!(toks[16], Tok::Unknown(b"-.5".to_vec()));
        assert_eq!(toks[17], Tok::Int(15));
    }
}
