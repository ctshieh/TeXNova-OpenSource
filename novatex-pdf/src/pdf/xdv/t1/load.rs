// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, t1_load.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-18.
//! t1_load.c: reads a PFB into the cff_font shape dvipdfmx converts from
//! (Top/Private DICTs, String INDEX, charset, decrypted charstrings and
//! Subrs, and the built-in encoding).

use super::cff::{CffDict, Strings};
use super::pst::{cstr, get_token, Tok};
use super::tables::{ISO_LATIN1_ENCODING, STANDARD_ENCODING};

const T1_EEKEY: u16 = 55665;
const T1_CHARKEY: u16 = 4330;
const CS_STR_LEN_MAX: i32 = 65536;
/// CFF_GLYPH_MAX = CFF_SID_MAX.
const CFF_GLYPH_MAX: i32 = 64999;
const MAX_ARGS: usize = 127;
const TYPE1_NAME_LEN_MAX: usize = 127;

/// An encoding vector: 256 optional glyph names.
pub(super) type EncVec = Vec<Option<Vec<u8>>>;

/// The cff_font fields a Type 1 font fills (init_cff_font).
#[derive(Clone, Debug, Default)]
pub(super) struct T1Font {
    /// The Name INDEX entry (cff_set_name).
    pub name: Vec<u8>,
    pub topdict: CffDict,
    pub private: CffDict,
    pub strings: Strings,
    /// The CharStrings INDEX: `count` slots in GID order, .notdef first.
    pub cstrings: Vec<Vec<u8>>,
    /// Subrs[0]; None when absent or empty.
    pub subrs: Option<Vec<Vec<u8>>>,
    /// charset format 0: SIDs of GIDs 1..
    pub charset: Vec<u16>,
}

/// t1_decrypt.
fn t1_decrypt(mut key: u16, src: &[u8], skip: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len().saturating_sub(skip));
    for (i, &c) in src.iter().enumerate() {
        if i >= skip {
            out.push(c ^ (key >> 8) as u8);
        }
        key = (u16::from(c).wrapping_add(key)).wrapping_mul(52845).wrapping_add(22719);
    }
    out
}

fn next(buf: &[u8], pos: &mut usize) -> Result<Option<Tok>, String> {
    get_token(buf, pos)
}

fn is_op(tok: &Option<Tok>, op: &str) -> bool {
    tok.as_ref().is_some_and(|tok| tok.is_op(op))
}

/// get_next_key: the next name token.
fn get_next_key(buf: &[u8], pos: &mut usize) -> Result<Option<Vec<u8>>, String> {
    while *pos < buf.len() {
        match next(buf, pos)? {
            None => break,
            Some(Tok::Name(name)) => return Ok(Some(cstr(name))),
            Some(_) => {}
        }
    }
    Ok(None)
}

/// seek_operator: skips past the operator `op`; false when not found.
fn seek_operator(buf: &[u8], pos: &mut usize, op: &str) -> Result<bool, String> {
    while *pos < buf.len() {
        match next(buf, pos)? {
            None => return Ok(false),
            Some(tok) if tok.is_op(op) => return Ok(true),
            Some(_) => {}
        }
    }
    Ok(false)
}

/// parse_svalue: a name or string value.
fn parse_svalue(buf: &[u8], pos: &mut usize) -> Result<Option<Vec<u8>>, String> {
    Ok(match next(buf, pos)? {
        Some(tok @ (Tok::Name(_) | Tok::Str(_))) => tok.sv(),
        _ => None,
    })
}

/// parse_bvalue: a boolean value, as 0/1.
fn parse_bvalue(buf: &[u8], pos: &mut usize) -> Result<Option<f64>, String> {
    Ok(match next(buf, pos)? {
        Some(Tok::Bool(value)) => Some(if value { 1.0 } else { 0.0 }),
        _ => None,
    })
}

/// parse_nvalue: a number or a `[...]`/`{...}` array of at most `max`
/// numbers; -1 on error, like the C.
fn parse_nvalue(buf: &[u8], pos: &mut usize, values: &mut Vec<f64>, max: usize) -> Result<i32, String> {
    values.clear();
    let tok = match next(buf, pos)? {
        None => return Ok(-1),
        Some(tok) => tok,
    };
    if let (Some(value), true) = (tok.number(), max > 0) {
        values.push(value);
        return Ok(1);
    }
    if tok == Tok::Mark {
        let mut last = None;
        while *pos < buf.len() {
            last = next(buf, pos)?;
            match &last {
                Some(tok) if tok.number().is_some() && values.len() < max => {
                    values.push(tok.number().unwrap_or(0.0));
                    last = None;
                }
                _ => break,
            }
        }
        let Some(last) = last else { return Ok(-1) };
        if !last.is_op("]") && !last.is_op("}") {
            return Ok(-1);
        }
        return Ok(values.len() as i32);
    }
    Ok(0)
}

/// try_put_or_putinterval: `dup num num getinterval num exch putinterval`
/// or `dup num exch num get put` (cmctt10.pfb).
fn try_put_or_putinterval(enc: &mut EncVec, buf: &[u8], pos: &mut usize) -> Result<bool, String> {
    let num1 = match next(buf, pos)?.and_then(|tok| tok.int()) {
        Some(n) if (0..=255).contains(&n) => n as usize,
        _ => return Ok(false),
    };
    let tok = match next(buf, pos)? {
        None => return Ok(false),
        Some(tok) => tok,
    };
    if tok.is_op("exch") {
        let num2 = match next(buf, pos)?.and_then(|tok| tok.int()) {
            Some(n) if (0..=255).contains(&n) => n as usize,
            _ => return Ok(false),
        };
        if !is_op(&next(buf, pos)?, "get") || !is_op(&next(buf, pos)?, "put") {
            return Ok(false);
        }
        enc[num1] = enc[num2].clone();
    } else if let Some(num2) = tok.int().filter(|&n| n >= 0 && n as usize + num1 <= 255) {
        let num2 = num2 as usize;
        if !is_op(&next(buf, pos)?, "getinterval") {
            return Ok(false);
        }
        let num3 = match next(buf, pos)?.and_then(|tok| tok.int()) {
            Some(n) if n >= 0 && n as usize + num2 <= 255 => n as usize,
            _ => return Ok(false),
        };
        if !is_op(&next(buf, pos)?, "exch") || !is_op(&next(buf, pos)?, "putinterval") {
            return Ok(false);
        }
        for i in 0..num2 {
            if enc[num1 + i].is_some() {
                enc[num3 + i] = enc[num1 + i].clone();
            }
        }
    } else {
        return Ok(false);
    }
    Ok(true)
}

/// parse_encoding.
fn parse_encoding(enc: &mut Option<&mut EncVec>, buf: &[u8], pos: &mut usize) -> Result<(), String> {
    let tok = next(buf, pos)?;
    let fill = |enc: &mut Option<&mut EncVec>, table: &[&str; 256]| {
        if let Some(enc) = enc {
            for (slot, name) in enc.iter_mut().zip(table.iter()) {
                *slot = if *name != ".notdef" { Some(name.as_bytes().to_vec()) } else { None };
            }
        }
    };
    if is_op(&tok, "StandardEncoding") {
        fill(enc, &STANDARD_ENCODING);
    } else if is_op(&tok, "ISOLatin1Encoding") {
        fill(enc, &ISO_LATIN1_ENCODING);
    } else if is_op(&tok, "ExpertEncoding") {
        if enc.is_some() {
            return Err("ExpertEncoding not supported.".into());
        }
    } else {
        seek_operator(buf, pos, "array")?;
        // Pick all sequences that match "dup n /Name put" until "def" or
        // "readonly".
        while *pos < buf.len() {
            let Some(tok) = next(buf, pos)? else { break };
            if tok.is_op("def") || tok.is_op("readonly") {
                break;
            } else if !tok.is_op("dup") {
                continue;
            }
            let tok = next(buf, pos)?;
            if is_op(&tok, "dup") {
                // possibly putinterval type
                if let Some(enc) = enc {
                    try_put_or_putinterval(enc, buf, pos)?;
                }
                continue;
            }
            let code = match tok.and_then(|tok| tok.int()) {
                Some(code) if (0..=255).contains(&code) => code as usize,
                _ => continue,
            };
            let name = match next(buf, pos)? {
                Some(Tok::Name(name)) => cstr(name),
                _ => continue,
            };
            if let Some(enc) = enc {
                enc[code] = Some(name);
            }
            if !is_op(&next(buf, pos)?, "put") {
                match enc {
                    Some(enc) => enc[code] = None,
                    // The C dereferences the NULL vector here.
                    None => return Err("Broken Type 1 Encoding array.".into()),
                }
                continue;
            }
        }
    }
    Ok(())
}

/// parse_subrs.
fn parse_subrs(font: &mut T1Font, buf: &[u8], pos: &mut usize, len_iv: i32) -> Result<(), String> {
    let count = match next(buf, pos)?.and_then(|tok| tok.int()) {
        Some(count) if count >= 0 => count as usize,
        _ => return Err("Parsing Subrs failed.".into()),
    };
    if count == 0 {
        font.subrs = None;
        return Ok(());
    }
    if !is_op(&next(buf, pos)?, "array") {
        return Err("Parsing Subrs failed.".into());
    }
    let mut subrs: Vec<Vec<u8>> = vec![Vec::new(); count];
    // dup subr# n-bytes RD n-binary-bytes NP
    let mut i = 0;
    while i < count {
        let Some(tok) = next(buf, pos)? else {
            return Err("Parsing Subrs failed.".into());
        };
        if tok.is_op("ND") || tok.is_op("|-") || tok.is_op("def") {
            break;
        } else if !tok.is_op("dup") {
            continue;
        }
        let idx = match next(buf, pos)?.and_then(|tok| tok.int()) {
            Some(idx) if idx >= 0 && (idx as usize) < count => idx as usize,
            _ => return Err("Parsing Subrs failed.".into()),
        };
        let len = match next(buf, pos)?.and_then(|tok| tok.int()) {
            Some(len) if (0..=CS_STR_LEN_MAX).contains(&len) => len as usize,
            _ => return Err("Parsing Subrs failed.".into()),
        };
        let tok = next(buf, pos)?;
        if !is_op(&tok, "RD") && !is_op(&tok, "-|") && !seek_operator(buf, pos, "readstring")? {
            return Err("Parsing Subrs failed.".into());
        }
        *pos += 1;
        if *pos + len >= buf.len() {
            return Err("Parsing Subrs failed.".into());
        }
        let data = &buf[*pos..*pos + len];
        if len_iv >= 0 {
            subrs[idx] = t1_decrypt(T1_CHARKEY, data, len_iv as usize);
        } else if len > 0 {
            subrs[idx] = data.to_vec();
        }
        *pos += len;
        i += 1;
    }
    if font.subrs.is_none() {
        font.subrs = Some(subrs);
    }
    // else: "Already found /Subrs; ignores the other /Subrs dicts."
    Ok(())
}

/// parse_charstrings.
fn parse_charstrings(font: &mut T1Font, buf: &[u8], pos: &mut usize, len_iv: i32) -> Result<(), String> {
    // /CharStrings n dict dup begin /GlyphName n-bytes RD -binary- ND ... end
    let count = match next(buf, pos)? {
        Some(Tok::Int(count)) if (0..=CFF_GLYPH_MAX).contains(&count) => count as usize,
        _ => return Ok(()), // Ignores non dict "/CharStrings ..."
    };
    let mut cstrings: Vec<Vec<u8>> = vec![Vec::new(); count];
    font.charset = vec![0; count.saturating_sub(1)];
    let mut have_notdef = false;
    seek_operator(buf, pos, "begin")?;
    let mut i = 0;
    while i < count {
        let tok = next(buf, pos)?;
        let gid = match &tok {
            Some(Tok::Name(name)) => {
                let name = cstr(name.clone());
                let gid = if name == b".notdef" {
                    have_notdef = true;
                    0
                } else if have_notdef {
                    i
                } else if i == count - 1 {
                    return Err("No .notdef glyph???".into());
                } else {
                    i + 1
                };
                if gid > 0 {
                    font.charset[gid - 1] = font.strings.add(&name, false);
                }
                gid
            }
            Some(tok) if tok.is_op("end") => break,
            _ => return Err("Broken CharStrings dictionary.".into()),
        };
        let len = match next(buf, pos)?.and_then(|tok| tok.int()) {
            Some(len) if (0..=CS_STR_LEN_MAX).contains(&len) => len as usize,
            _ => return Err("Broken CharStrings dictionary.".into()),
        };
        let tok = next(buf, pos)?;
        if !is_op(&tok, "RD") && !is_op(&tok, "-|") && !seek_operator(buf, pos, "readstring")? {
            return Err("Broken CharStrings dictionary.".into());
        }
        if *pos + len + 1 >= buf.len() {
            return Err("Broken CharStrings dictionary.".into());
        }
        *pos += 1;
        let data = &buf[*pos..*pos + len];
        cstrings[gid] = if len_iv >= 0 { t1_decrypt(T1_CHARKEY, data, len_iv as usize) } else { data.to_vec() };
        *pos += len;
        let tok = next(buf, pos)?;
        if !is_op(&tok, "ND") && !is_op(&tok, "|-") {
            return Err("Broken CharStrings dictionary.".into());
        }
        i += 1;
    }
    font.cstrings = cstrings;
    Ok(())
}

/// parse_part2: the eexec-encrypted Private dictionary.
fn parse_part2(font: &mut T1Font, buf: &[u8], pos: &mut usize) -> Result<(), String> {
    let mut argv = Vec::new();
    let mut len_iv = 4;
    while *pos < buf.len() {
        let Some(key) = get_next_key(buf, pos)? else { break };
        let key_str = String::from_utf8_lossy(&key).into_owned();
        match key_str.as_str() {
            "Subrs" => parse_subrs(font, buf, pos, len_iv)?,
            "CharStrings" => parse_charstrings(font, buf, pos, len_iv)?,
            "lenIV" => {
                if parse_nvalue(buf, pos, &mut argv, 1)? != 1 {
                    return Err("1 values expected.".into());
                }
                len_iv = argv[0] as i32;
            }
            "BlueValues" | "OtherBlues" | "FamilyBlues" | "FamilyOtherBlues" | "StemSnapH" | "StemSnapV" => {
                // Operand values are delta in CFF font dictionary encoding.
                let argn = parse_nvalue(buf, pos, &mut argv, MAX_ARGS)?;
                if argn < 0 {
                    return Err("0 values expected.".into());
                }
                let argn = argn as usize;
                font.private.add(&key_str, argn)?;
                for i in (0..argn).rev() {
                    let value = if i == 0 { argv[i] } else { argv[i] - argv[i - 1] };
                    font.private.set(&key_str, i, value)?;
                }
            }
            "StdHW" | "StdVW" | "BlueScale" | "BlueShift" | "BlueFuzz" | "LanguageGroup" | "ExpansionFactor" => {
                if parse_nvalue(buf, pos, &mut argv, 1)? != 1 {
                    return Err("1 values expected.".into());
                }
                font.private.add(&key_str, 1)?;
                font.private.set(&key_str, 0, argv[0])?;
            }
            "ForceBold" => {
                let Some(value) = parse_bvalue(buf, pos)? else {
                    return Err("1 values expected.".into());
                };
                if value != 0.0 {
                    font.private.add(&key_str, 1)?;
                    font.private.set(&key_str, 0, 1.0)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// parse_part1: the cleartext font dictionary.
fn parse_part1(font: &mut T1Font, enc: &mut Option<&mut EncVec>, buf: &[u8], pos: &mut usize) -> Result<(), String> {
    let mut argv = Vec::new();
    if !seek_operator(buf, pos, "begin")? {
        return Err("Reading PFB (ASCII part) file failed.".into());
    }
    while *pos < buf.len() {
        let Some(key) = get_next_key(buf, pos)? else { break };
        let key_str = String::from_utf8_lossy(&key).into_owned();
        match key_str.as_str() {
            "Encoding" => parse_encoding(enc, buf, pos)?,
            "FontName" => {
                let Some(mut value) = parse_svalue(buf, pos)? else {
                    return Err("1 values expected.".into());
                };
                value.truncate(TYPE1_NAME_LEN_MAX);
                font.name = value;
            }
            "FontType" => {
                if parse_nvalue(buf, pos, &mut argv, 1)? != 1 {
                    return Err("1 values expected.".into());
                }
                if argv[0] != 1.0 {
                    return Err(format!("FontType {} not supported.", argv[0] as i32));
                }
            }
            "ItalicAngle" | "StrokeWidth" | "PaintType" => {
                if parse_nvalue(buf, pos, &mut argv, 1)? != 1 {
                    return Err("1 values expected.".into());
                }
                if argv[0] != 0.0 {
                    font.topdict.add(&key_str, 1)?;
                    font.topdict.set(&key_str, 0, argv[0])?;
                }
            }
            // Spelled with a capital L in t1_load.c, so it never matches a
            // real font's UnderlinePosition; were it to, cff_dict_add fails.
            "UnderLinePosition" | "UnderLineThickness" => {
                if parse_nvalue(buf, pos, &mut argv, 1)? != 1 {
                    return Err("1 values expected.".into());
                }
                font.topdict.add(&key_str, 1)?;
                font.topdict.set(&key_str, 0, argv[0])?;
            }
            "FontBBox" => {
                if parse_nvalue(buf, pos, &mut argv, 4)? != 4 {
                    return Err("4 values expected.".into());
                }
                font.topdict.add(&key_str, 4)?;
                for (i, &value) in argv.iter().enumerate() {
                    font.topdict.set(&key_str, i, value)?;
                }
            }
            "FontMatrix" => {
                if parse_nvalue(buf, pos, &mut argv, 6)? != 6 {
                    return Err("6 values expected.".into());
                }
                if argv[..] != [0.001, 0.0, 0.0, 0.001, 0.0, 0.0] {
                    font.topdict.add(&key_str, 6)?;
                    for (i, &value) in argv.iter().enumerate() {
                        font.topdict.set(&key_str, i, value)?;
                    }
                }
            }
            "version" | "Notice" | "FullName" | "FamilyName" | "Weight" | "Copyright" => {
                let Some(value) = parse_svalue(buf, pos)? else {
                    return Err("1 values expected.".into());
                };
                font.topdict.add(&key_str, 1)?;
                let sid = match font.strings.get_sid(&value) {
                    Some(sid) => sid,
                    None => font.strings.add(&value, false),
                };
                font.topdict.set(&key_str, 0, f64::from(sid))?;
            }
            "IsFixedPitch" => {
                let Some(value) = parse_bvalue(buf, pos)? else {
                    return Err("1 values expected.".into());
                };
                if value != 0.0 {
                    font.private.add(&key_str, 1)?;
                    font.private.set(&key_str, 0, 1.0)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// is_pfb.
pub(super) fn is_pfb(data: &[u8]) -> bool {
    if data.len() < 20 || data[0] != 128 || data[1] > 3 {
        return false;
    }
    let sig = &data[6..20];
    sig.starts_with(b"%!PS-AdobeFont") || sig.starts_with(b"%!FontType1") || sig.starts_with(b"%!PS")
}

const PFB_SEG_TYPE_ASCII: u8 = 1;
const PFB_SEG_TYPE_BINARY: u8 = 2;

/// get_pfb_segment: concatenates the consecutive segments of
/// `expected_type` from `*pos`.
fn get_pfb_segment(data: &[u8], pos: &mut usize, expected_type: u8) -> Result<Vec<u8>, String> {
    let mut buffer = Vec::new();
    loop {
        let Some(&ch) = data.get(*pos) else { break };
        if ch != 128 {
            return Err("Not a pfb file?".into());
        }
        if data.get(*pos + 1) != Some(&expected_type) {
            break;
        }
        let header = data.get(*pos + 2..*pos + 6).ok_or("Broken PFB segment header.")?;
        let slen = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let body = data.get(*pos + 6..*pos + 6 + slen).ok_or("Truncated PFB segment.")?;
        buffer.extend_from_slice(body);
        *pos += 6 + slen;
    }
    if buffer.is_empty() {
        return Err("PFB segment length zero?".into());
    }
    Ok(buffer)
}

/// t1_get_standard_glyph.
pub(super) fn standard_glyph(code: u8) -> &'static str {
    STANDARD_ENCODING[usize::from(code)]
}

/// t1_get_fontname.
pub(super) fn get_fontname(data: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut pos = 0;
    let buf = get_pfb_segment(data, &mut pos, PFB_SEG_TYPE_ASCII)?;
    let mut pos = 0;
    if !seek_operator(&buf, &mut pos, "begin")? {
        return Ok(None);
    }
    while pos < buf.len() {
        let Some(key) = get_next_key(&buf, &mut pos)? else { break };
        if key == b"FontName" {
            if let Some(mut value) = parse_svalue(&buf, &mut pos)? {
                value.truncate(TYPE1_NAME_LEN_MAX);
                return Ok(Some(value));
            }
        }
    }
    Ok(None)
}

/// t1_load_font (mode 0). `enc` receives the built-in encoding when given.
pub(super) fn load_font(data: &[u8], mut enc: Option<&mut EncVec>) -> Result<T1Font, String> {
    let mut font = T1Font::default();
    // init_cff_font: an empty _string INDEX.
    font.strings.next = Some(Vec::new());
    let mut seg = 0;
    let ascii = get_pfb_segment(data, &mut seg, PFB_SEG_TYPE_ASCII)?;
    let mut pos = 0;
    parse_part1(&mut font, &mut enc, &ascii, &mut pos)?;
    let binary = get_pfb_segment(data, &mut seg, PFB_SEG_TYPE_BINARY)?;
    let binary = t1_decrypt(T1_EEKEY, &binary, 0);
    let mut pos = 4.min(binary.len());
    parse_part2(&mut font, &binary, &mut pos)?;
    font.strings.update();
    Ok(font)
}
