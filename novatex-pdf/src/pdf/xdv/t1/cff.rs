// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, cff.c, cff_dict.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
// Changed by TeXNova between 2026-12-17 and 2026-12-18.
//! The parts of cff.c and cff_dict.c that the Type 1 → Type 1C path uses:
//! DICTs, the String INDEX, INDEX packing, Encoding and charset packing.
//! Kept private to the Type 1 port.

use super::tables::CFF_STDSTR;

/// CFF_STDSTR_MAX.
pub(super) const STDSTR_MAX: u16 = 391;

const CFF_TYPE_INTEGER: i32 = 1 << 0;
const CFF_TYPE_REAL: i32 = 1 << 1;
const CFF_TYPE_NUMBER: i32 = CFF_TYPE_INTEGER | CFF_TYPE_REAL;
const CFF_TYPE_BOOLEAN: i32 = 1 << 2;
const CFF_TYPE_SID: i32 = 1 << 3;
const CFF_TYPE_ARRAY: i32 = 1 << 4;
const CFF_TYPE_DELTA: i32 = 1 << 5;
const CFF_TYPE_ROS: i32 = 1 << 6;
const CFF_TYPE_OFFSET: i32 = 1 << 7;
const CFF_TYPE_SZOFF: i32 = 1 << 8;

const CFF_LAST_DICT_OP1: usize = 22;
const CFF_LAST_DICT_OP: usize = 22 + 39;

/// dict_operator (cff_dict.c).
const DICT_OPERATOR: [(Option<&str>, i32); CFF_LAST_DICT_OP] = [
    (Some("version"), CFF_TYPE_SID),
    (Some("Notice"), CFF_TYPE_SID),
    (Some("FullName"), CFF_TYPE_SID),
    (Some("FamilyName"), CFF_TYPE_SID),
    (Some("Weight"), CFF_TYPE_SID),
    (Some("FontBBox"), CFF_TYPE_ARRAY),
    (Some("BlueValues"), CFF_TYPE_DELTA),
    (Some("OtherBlues"), CFF_TYPE_DELTA),
    (Some("FamilyBlues"), CFF_TYPE_DELTA),
    (Some("FamilyOtherBlues"), CFF_TYPE_DELTA),
    (Some("StdHW"), CFF_TYPE_NUMBER),
    (Some("StdVW"), CFF_TYPE_NUMBER),
    (None, -1),
    (Some("UniqueID"), CFF_TYPE_NUMBER),
    (Some("XUID"), CFF_TYPE_ARRAY),
    (Some("charset"), CFF_TYPE_OFFSET),
    (Some("Encoding"), CFF_TYPE_OFFSET),
    (Some("CharStrings"), CFF_TYPE_OFFSET),
    (Some("Private"), CFF_TYPE_SZOFF),
    (Some("Subrs"), CFF_TYPE_OFFSET),
    (Some("defaultWidthX"), CFF_TYPE_NUMBER),
    (Some("nominalWidthX"), CFF_TYPE_NUMBER),
    (Some("Copyright"), CFF_TYPE_SID),
    (Some("IsFixedPitch"), CFF_TYPE_BOOLEAN),
    (Some("ItalicAngle"), CFF_TYPE_NUMBER),
    (Some("UnderlinePosition"), CFF_TYPE_NUMBER),
    (Some("UnderlineThickness"), CFF_TYPE_NUMBER),
    (Some("PaintType"), CFF_TYPE_NUMBER),
    (Some("CharstringType"), CFF_TYPE_NUMBER),
    (Some("FontMatrix"), CFF_TYPE_ARRAY),
    (Some("StrokeWidth"), CFF_TYPE_NUMBER),
    (Some("BlueScale"), CFF_TYPE_NUMBER),
    (Some("BlueShift"), CFF_TYPE_NUMBER),
    (Some("BlueFuzz"), CFF_TYPE_NUMBER),
    (Some("StemSnapH"), CFF_TYPE_DELTA),
    (Some("StemSnapV"), CFF_TYPE_DELTA),
    (Some("ForceBold"), CFF_TYPE_BOOLEAN),
    (None, -1),
    (None, -1),
    (Some("LanguageGroup"), CFF_TYPE_NUMBER),
    (Some("ExpansionFactor"), CFF_TYPE_NUMBER),
    (Some("InitialRandomSeed"), CFF_TYPE_NUMBER),
    (Some("SyntheticBase"), CFF_TYPE_NUMBER),
    (Some("PostScript"), CFF_TYPE_SID),
    (Some("BaseFontName"), CFF_TYPE_SID),
    (Some("BaseFontBlend"), CFF_TYPE_DELTA),
    (None, -1),
    (None, -1),
    (None, -1),
    (None, -1),
    (None, -1),
    (None, -1),
    (Some("ROS"), CFF_TYPE_ROS),
    (Some("CIDFontVersion"), CFF_TYPE_NUMBER),
    (Some("CIDFontRevision"), CFF_TYPE_NUMBER),
    (Some("CIDFontType"), CFF_TYPE_NUMBER),
    (Some("CIDCount"), CFF_TYPE_NUMBER),
    (Some("UIDBase"), CFF_TYPE_NUMBER),
    (Some("FDArray"), CFF_TYPE_OFFSET),
    (Some("FDSelect"), CFF_TYPE_OFFSET),
    (Some("FontName"), CFF_TYPE_SID),
];

#[derive(Clone, Debug)]
struct DictEntry {
    id: usize,
    values: Vec<f64>,
}

impl DictEntry {
    fn key(&self) -> &'static str {
        DICT_OPERATOR[self.id].0.unwrap_or("")
    }
}

/// cff_dict: entries in insertion order.
#[derive(Clone, Debug, Default)]
pub(super) struct CffDict {
    entries: Vec<DictEntry>,
}

impl CffDict {
    pub fn new() -> Self {
        Self::default()
    }

    /// cff_dict_add: adds `key` with `count` zero values unless present.
    pub fn add(&mut self, key: &str, count: usize) -> Result<(), String> {
        let id = DICT_OPERATOR
            .iter()
            .position(|(name, _)| *name == Some(key))
            .ok_or_else(|| "CFF: Unknown CFF DICT operator.".to_string())?;
        if let Some(entry) = self.entries.iter().find(|entry| entry.id == id) {
            if entry.values.len() != count {
                return Err("CFF: Inconsistent DICT argument number.".into());
            }
            return Ok(());
        }
        self.entries.push(DictEntry { id, values: vec![0.0; count] });
        Ok(())
    }

    /// cff_dict_known.
    pub fn known(&self, key: &str) -> bool {
        self.entries.iter().any(|entry| entry.key() == key && !entry.values.is_empty())
    }

    /// cff_dict_get.
    pub fn get(&self, key: &str, idx: usize) -> Result<f64, String> {
        match self.entries.iter().find(|entry| entry.key() == key) {
            Some(entry) => {
                entry.values.get(idx).copied().ok_or_else(|| "CFF: Invalid index number.".to_string())
            }
            None => Err(format!("CFF: DICT entry \"{key}\" not found.")),
        }
    }

    /// cff_dict_set.
    pub fn set(&mut self, key: &str, idx: usize, value: f64) -> Result<(), String> {
        match self.entries.iter_mut().find(|entry| entry.key() == key) {
            Some(entry) => match entry.values.get_mut(idx) {
                Some(slot) => {
                    *slot = value;
                    Ok(())
                }
                None => Err("CFF: Invalid index number.".into()),
            },
            None => Err(format!("CFF: DICT entry \"{key}\" not found.")),
        }
    }

    /// cff_dict_pack: ROS first, then everything else in order.
    pub fn pack(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(entry) = self.entries.iter().find(|entry| entry.key() == "ROS") {
            put_dict_entry(entry, &mut out);
        }
        for entry in self.entries.iter().filter(|entry| entry.key() != "ROS") {
            put_dict_entry(entry, &mut out);
        }
        out
    }

    /// cff_dict_update: re-registers SID values in the new String INDEX.
    pub fn update(&mut self, strings: &mut Strings) -> Result<(), String> {
        for entry in &mut self.entries {
            if entry.values.is_empty() {
                continue;
            }
            let argtype = DICT_OPERATOR[entry.id].1;
            let slots = if argtype == CFF_TYPE_SID {
                1
            } else if argtype == CFF_TYPE_ROS {
                2
            } else {
                0
            };
            for slot in entry.values.iter_mut().take(slots) {
                // cff_get_string on a double SID: the C converts to s_SID.
                let sid = *slot as u16;
                let text = strings.get_string(sid).ok_or_else(|| "CFF: Invalid SID".to_string())?;
                *slot = f64::from(strings.add(&text, true));
            }
        }
        Ok(())
    }
}

/// put_dict_entry.
fn put_dict_entry(entry: &DictEntry, out: &mut Vec<u8>) {
    if entry.values.is_empty() {
        return;
    }
    let argtype = DICT_OPERATOR[entry.id].1;
    let offset = argtype == CFF_TYPE_OFFSET || argtype == CFF_TYPE_SZOFF;
    for &value in &entry.values {
        put_number(value, out, offset);
    }
    if entry.id < CFF_LAST_DICT_OP1 {
        out.push(entry.id as u8);
    } else {
        out.push(12);
        out.push((entry.id - CFF_LAST_DICT_OP1) as u8);
    }
}

/// cff_dict_put_number.
fn put_number(value: f64, out: &mut Vec<u8>, offset: bool) {
    let nearint = (value + 0.5).floor();
    if offset {
        let lvalue = value as i32;
        out.push(29);
        out.extend_from_slice(&lvalue.to_be_bytes());
    } else if value > f64::from(i32::MAX) || value < f64::from(i32::MIN) || (value - nearint).abs() > 1.0e-5 {
        pack_real(value, out);
    } else {
        pack_integer(nearint as i32, out);
    }
}

/// pack_integer.
fn pack_integer(value: i32, out: &mut Vec<u8>) {
    if (-107..=107).contains(&value) {
        out.push((value + 139) as u8);
    } else if (108..=1131).contains(&value) {
        let value = 0xf700 + value - 108;
        out.push((value >> 8) as u8);
        out.push(value as u8);
    } else if (-1131..=-108).contains(&value) {
        let value = 0xfb00 - value - 108;
        out.push((value >> 8) as u8);
        out.push(value as u8);
    } else if (-32768..=32767).contains(&value) {
        out.push(28);
        out.push((value >> 8) as u8);
        out.push(value as u8);
    } else {
        out.push(29);
        out.extend_from_slice(&value.to_be_bytes());
    }
}

/// sprintf("%.13g", value) for a positive finite value.
pub(super) fn format_g13(value: f64) -> String {
    const PREC: i32 = 13;
    let sci = format!("{:.*e}", (PREC - 1) as usize, value);
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let strip = |text: String| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text
        }
    };
    if exp < -4 || exp >= PREC {
        let mantissa = strip(mantissa.to_string());
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exp.abs())
    } else {
        strip(format!("{:.*}", (PREC - 1 - exp) as usize, value))
    }
}

/// pack_real.
fn pack_real(mut value: f64, out: &mut Vec<u8>) {
    let base = out.len();
    out.push(30);
    if value == 0.0 {
        out.push(0x0f);
        return;
    }
    let mut pos = 2usize;
    if value < 0.0 {
        out.push(0xe0);
        value = -value;
        pos += 1;
    }
    let text = format_g13(value);
    let bytes = text.as_bytes();
    let mut i = 0;
    let put = |out: &mut Vec<u8>, pos: &mut usize, ch: u8| {
        if *pos % 2 == 1 {
            out[base + *pos / 2] += ch;
        } else {
            out.push(ch << 4);
        }
        *pos += 1;
    };
    while i < bytes.len() {
        let ch = match bytes[i] {
            b'.' => 0x0a,
            c @ b'0'..=b'9' => c - b'0',
            b'e' => {
                i += 1;
                if bytes.get(i) == Some(&b'-') {
                    0x0c
                } else {
                    0x0b
                }
            }
            _ => 0, // unreachable: %g only produces the above
        };
        put(out, &mut pos, ch);
        i += 1;
    }
    if pos % 2 == 1 {
        out[base + pos / 2] += 0x0f;
    } else {
        out.push(0xff);
    }
}

/// The two String INDEXes of a cff_font: `string` (the current one,
/// used for lookups) and `_string` (the one being built).
#[derive(Clone, Debug, Default)]
pub(super) struct Strings {
    /// cff->string; None is a NULL index.
    pub string: Option<Vec<Vec<u8>>>,
    /// cff->_string.
    pub next: Option<Vec<Vec<u8>>>,
}

impl Strings {
    /// cff_get_string.
    pub fn get_string(&self, sid: u16) -> Option<Vec<u8>> {
        if sid < STDSTR_MAX {
            return Some(CFF_STDSTR[usize::from(sid)].as_bytes().to_vec());
        }
        let strings = self.string.as_ref()?;
        strings.get(usize::from(sid - STDSTR_MAX)).cloned()
    }

    /// cff_get_sid: String INDEX first, then the standard strings.
    pub fn get_sid(&self, text: &[u8]) -> Option<u16> {
        if let Some(strings) = &self.string {
            if let Some(i) = strings.iter().position(|s| s == text) {
                return Some(i as u16 + STDSTR_MAX);
            }
        }
        CFF_STDSTR.iter().position(|s| s.as_bytes() == text).map(|i| i as u16)
    }

    /// cff_get_seac_sid: standard strings only; -1 (as s_SID 0xffff) else.
    pub fn get_seac_sid(text: &[u8]) -> u16 {
        CFF_STDSTR.iter().position(|s| s.as_bytes() == text).map(|i| i as u16).unwrap_or(0xffff)
    }

    /// cff_match_string.
    pub fn match_string(&self, text: &[u8], sid: u16) -> Result<bool, String> {
        if sid < STDSTR_MAX {
            return Ok(CFF_STDSTR[usize::from(sid)].as_bytes() == text);
        }
        let i = usize::from(sid - STDSTR_MAX);
        match self.string.as_ref().and_then(|strings| strings.get(i)) {
            Some(s) => Ok(s == text),
            None => Err("Invalid SID".into()),
        }
    }

    /// cff_update_string.
    pub fn update(&mut self) {
        self.string = self.next.take();
    }

    /// cff_add_string: `unique` reuses standard or already added strings.
    pub fn add(&mut self, text: &[u8], unique: bool) -> u16 {
        let strings = self.next.get_or_insert_with(Vec::new);
        if unique {
            if let Some(i) = CFF_STDSTR.iter().position(|s| s.as_bytes() == text) {
                return i as u16;
            }
            if let Some(i) = strings.iter().position(|s| s == text) {
                return i as u16 + STDSTR_MAX;
            }
        }
        strings.push(text.to_vec());
        (strings.len() - 1) as u16 + STDSTR_MAX
    }
}

/// cff_index_size for an INDEX of `items`.
pub(super) fn index_size(items: &[Vec<u8>]) -> usize {
    if items.is_empty() {
        return 2;
    }
    let datalen: usize = items.iter().map(Vec::len).sum();
    3 + offsize(datalen) * (items.len() + 1) + datalen
}

fn offsize(datalen: usize) -> usize {
    if datalen < 0xff {
        1
    } else if datalen < 0xffff {
        2
    } else if datalen < 0xff_ffff {
        3
    } else {
        4
    }
}

/// cff_pack_index.
pub(super) fn pack_index(items: &[Vec<u8>], out: &mut Vec<u8>) {
    if items.is_empty() {
        out.extend_from_slice(&[0, 0]);
        return;
    }
    let datalen: usize = items.iter().map(Vec::len).sum();
    let size = offsize(datalen);
    out.push((items.len() >> 8) as u8);
    out.push(items.len() as u8);
    out.push(size as u8);
    let mut offset = 1usize;
    let put = |out: &mut Vec<u8>, offset: usize| {
        out.extend_from_slice(&(offset as u32).to_be_bytes()[4 - size..]);
    };
    put(out, offset);
    for item in items {
        offset += item.len();
        put(out, offset);
    }
    for item in items {
        out.extend_from_slice(item);
    }
}

/// cff_encoding in format 1 (with supplements when format & 0x80).
#[derive(Clone, Debug, Default)]
pub(super) struct Encoding {
    pub format: u8,
    /// (first, n_left) ranges.
    pub ranges: Vec<(u8, u8)>,
    /// (code, glyph SID) supplements.
    pub supps: Vec<(u8, u16)>,
}

impl Encoding {
    /// cff_pack_encoding (formats 0x01 / 0x81 only).
    pub fn pack(&self, out: &mut Vec<u8>) {
        out.push(self.format);
        out.push(self.ranges.len() as u8);
        for &(first, n_left) in &self.ranges {
            out.push(first);
            out.push(n_left);
        }
        if self.format & 0x80 != 0 {
            out.push(self.supps.len() as u8);
            for &(code, glyph) in &self.supps {
                out.push(code);
                out.extend_from_slice(&glyph.to_be_bytes());
            }
        }
    }
}

/// cff_pack_charsets for format 0.
pub(super) fn pack_charset(glyphs: &[u16], out: &mut Vec<u8>) {
    out.push(0);
    for sid in glyphs {
        out.extend_from_slice(&sid.to_be_bytes());
    }
}

/// cff_glyph_lookup for a format 0 charset: the GID of `glyph`, 0 when it
/// is missing (or is .notdef / NULL).
pub(super) fn glyph_lookup(charset: &[u16], strings: &Strings, glyph: Option<&[u8]>) -> Result<u16, String> {
    let glyph = match glyph {
        None => return Ok(0),
        Some(glyph) if glyph == b".notdef" => return Ok(0),
        Some(glyph) => glyph,
    };
    for (i, &sid) in charset.iter().enumerate() {
        if strings.match_string(glyph, sid)? {
            return Ok((i + 1) as u16);
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g13_matches_printf() {
        assert_eq!(format_g13(0.04379), "0.04379");
        assert_eq!(format_g13(14.04), "14.04");
        assert_eq!(format_g13(0.000123), "0.000123");
        assert_eq!(format_g13(0.0000123), "1.23e-05");
        assert_eq!(format_g13(1e20), "1e+20");
        assert_eq!(format_g13(0.1 + 0.2), "0.3");
    }

    #[test]
    fn packs_reals() {
        let mut out = Vec::new();
        pack_real(-14.04, &mut out);
        assert_eq!(out, [30, 0xe1, 0x4a, 0x04, 0xff]);
        out.clear();
        pack_real(0.04379, &mut out);
        assert_eq!(out, [30, 0x0a, 0x04, 0x37, 0x9f]);
        out.clear();
        pack_real(1.23e-5, &mut out);
        assert_eq!(out, [30, 0x1a, 0x23, 0xc0, 0x5f]);
    }
}
