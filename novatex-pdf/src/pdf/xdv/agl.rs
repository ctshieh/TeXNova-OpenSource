// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, agl.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-18.
//! Adobe Glyph List lookups as xdvipdfmx does them (agl.c): glyph names to
//! Unicode for ToUnicode CMaps.

use std::collections::HashMap;

/// texglyphlist.txt, pdfglyphlist.txt and glyphlist.txt, loaded in that
/// order; a name's first entry wins.
#[derive(Clone, Debug, Default)]
pub struct GlyphList {
    map: HashMap<String, Vec<u32>>,
}

const MODIFIERS: [&str; 20] = [
    "acute", "breve", "caron", "cedilla", "circumflex", "dieresis", "dotaccent", "grave", "hungarumlaut", "macron", "ogonek",
    "ring", "tilde", "commaaccent", "slash", "ampersand", "exclam", "exclamdown", "question", "questiondown",
];

const VARIANTS: [(&str, Option<&str>); 13] = [
    ("small", Some("sc")),
    ("swash", None),
    ("superior", None),
    ("inferior", None),
    ("numerator", None),
    ("denominator", None),
    ("oldstyle", None),
    ("display", None),
    ("text", None),
    ("big", None),
    ("bigg", None),
    ("Big", None),
    ("Bigg", None),
];

impl GlyphList {
    /// The lists' texts in xdvipdfmx's loading order: texglyphlist.txt,
    /// pdfglyphlist.txt, glyphlist.txt.
    pub fn new(lists: &[&str]) -> Self {
        const VALID: &[u8] = b"!\"#$&'*+,-.0123456789:;=?@ABCDEFGHIJKLMNOPQRSTUVWXYZ\\^_`abcdefghijklmnopqrstuvwxyz|~";
        let mut map: HashMap<String, Vec<u32>> = HashMap::new();
        for text in lists {
            for line in text.lines() {
                let line = line.trim_start_matches([' ', '\t', '\r']);
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some(semicolon) = line.find(';') else { continue };
                if semicolon == 0 {
                    continue;
                }
                let name_len = line.bytes().take_while(|byte| VALID.contains(byte)).count().min(semicolon);
                let name = &line[..name_len];
                if name.is_empty() || line[name_len..semicolon].trim() != "" {
                    continue;
                }
                let mut unicodes = Vec::new();
                for word in line[semicolon + 1..].split_ascii_whitespace() {
                    if !word.bytes().next().is_some_and(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte)) {
                        break;
                    }
                    let digits: String = word.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                    let Ok(value) = u32::from_str_radix(&digits, 16) else { break };
                    unicodes.push(value);
                    if digits.len() != word.len() {
                        break;
                    }
                }
                if unicodes.is_empty() {
                    continue;
                }
                map.entry(name.to_owned()).or_insert(unicodes);
            }
        }
        Self { map }
    }

    fn lookup(&self, name: &str) -> Option<&[u32]> {
        self.map.get(name).map(Vec::as_slice)
    }

    /// The AGL entry for one name component, normalized as
    /// agl_normalized_name when missing or a single PUA value.
    fn component(&self, name: &str) -> Option<&[u32]> {
        let found = self.lookup(name);
        if found.is_none_or(|unicodes| unicodes.len() == 1 && is_pua(unicodes[0])) {
            if let Some(normal) = normalized_name(name) {
                return self.lookup(&normal).or(found);
            }
        }
        found
    }

    /// agl_get_unicodes: None when any component has no mapping.
    pub fn unicodes(&self, glyph: &str) -> Option<Vec<u32>> {
        let base = glyph.split('.').next().unwrap_or("");
        let mut out = Vec::new();
        for part in split_components(base)? {
            if is_unicode_name(part) {
                if part.as_bytes().get(1) != Some(&b'n') {
                    out.push(xtol(&part[1..])?);
                } else {
                    let digits = &part.as_bytes()[3..];
                    for chunk in digits.chunks(4) {
                        out.push(xtol(std::str::from_utf8(chunk).ok()?)?);
                    }
                }
            } else {
                out.extend_from_slice(self.component(part)?);
            }
        }
        Some(out)
    }

    /// agl_sput_UTF16BE: the UTF-16BE text and how many components failed.
    pub fn utf16(&self, glyph: &str) -> (Vec<u8>, usize) {
        let base = glyph.split('.').next().unwrap_or("");
        let mut out = Vec::new();
        let mut fail = 0;
        let mut rest = base;
        while !rest.is_empty() {
            let (part, next) = match rest.find('_') {
                Some(0) => return (out, fail + 1),
                Some(at) => (&rest[..at], &rest[at + 1..]),
                None => (rest, ""),
            };
            if is_unicode_name(part) {
                let before = out.len();
                if part.as_bytes()[1] != b'n' {
                    if let Some(value) = xtol(&part[1..]) {
                        encode_utf16(value, &mut out);
                    }
                } else {
                    for chunk in part.as_bytes()[3..].chunks(4) {
                        if let Some(value) = std::str::from_utf8(chunk).ok().and_then(xtol) {
                            encode_utf16(value, &mut out);
                        }
                    }
                }
                if out.len() == before {
                    fail += 1;
                }
            } else {
                match self.component(part) {
                    Some(unicodes) => unicodes.iter().for_each(|&value| encode_utf16(value, &mut out)),
                    None => fail += 1,
                }
            }
            rest = next;
        }
        (out, fail)
    }
}

fn split_components(base: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut rest = base;
    while !rest.is_empty() {
        match rest.find('_') {
            Some(0) => return None,
            Some(at) => {
                parts.push(&rest[..at]);
                rest = &rest[at + 1..];
            }
            None => {
                parts.push(rest);
                break;
            }
        }
    }
    Some(parts)
}

fn xtol(digits: &str) -> Option<u32> {
    let mut value: i64 = 0;
    for byte in digits.bytes() {
        value <<= 4;
        value += match byte {
            b'0'..=b'9' => i64::from(byte - b'0'),
            b'A'..=b'F' => i64::from(byte - b'A' + 10),
            _ => return None,
        };
    }
    u32::try_from(value as i32).ok()
}

fn is_pua(value: u32) -> bool {
    (0xE000..=0xF8FF).contains(&value) || (0xF0000..=0xFFFFD).contains(&value) || (0x100000..=0x10FFFD).contains(&value)
}

/// agl_name_is_unicode.
pub(crate) fn is_unicode_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let len = name.find('.').unwrap_or(name.len());
    let upper_hex = |byte: u8| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte);
    if len >= 7 && (len - 3) % 4 == 0 && name.starts_with("uni") {
        upper_hex(bytes[3])
    } else if (5..=7).contains(&len) && bytes[0] == b'u' {
        bytes[1..len - 1].iter().all(|&byte| upper_hex(byte))
    } else {
        false
    }
}

fn skip_capital(p: &str) -> usize {
    if p.starts_with("AE") || p.starts_with("OE") {
        2
    } else if p.starts_with("Eth") {
        3
    } else if p.starts_with("Thorn") {
        5
    } else if p.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
        1
    } else {
        0
    }
}

/// skip_modifier, with its memcmp of the remaining length.
fn skip_modifier(p: &str) -> usize {
    for modifier in MODIFIERS {
        if p.len() >= modifier.len() && p.as_bytes() == modifier.as_bytes().get(..p.len()).unwrap_or(&[]) {
            return modifier.len();
        }
    }
    0
}

fn is_smallcap(name: &str) -> bool {
    if name.len() < 6 || !name.ends_with("small") {
        return false;
    }
    let mut p = &name[..name.len() - 5];
    let mut len = p.len();
    let slen = skip_modifier(p);
    if slen == len {
        return true;
    } else if slen > 0 {
        return false;
    }
    let capital = skip_capital(p);
    len -= capital;
    p = &p[capital..];
    if len == 0 {
        return true;
    }
    while len > 0 {
        let slen = skip_modifier(p);
        if slen == 0 {
            return false;
        }
        len = len.saturating_sub(slen);
        p = p.get(slen..).unwrap_or("");
    }
    true
}

/// agl_normalized_name's base name.
fn normalized_name(name: &str) -> Option<String> {
    if let Some(dot) = name.find('.') {
        return Some(name[..dot].to_owned());
    }
    if is_smallcap(name) {
        return Some(name[..name.len() - 5].to_ascii_lowercase());
    }
    for (key, _) in VARIANTS.iter().skip(1) {
        if name.len() > key.len() && name.ends_with(key) {
            return Some(name[..name.len() - key.len()].to_owned());
        }
    }
    Some(name.to_owned())
}

/// UC_UTF16BE_encode_char.
pub(crate) fn encode_utf16(value: u32, out: &mut Vec<u8>) {
    if value <= 0xFFFF {
        out.extend((value as u16).to_be_bytes());
    } else if value <= 0x10FFFF {
        let value = value - 0x10000;
        out.extend((0xD800 + (value >> 10) as u16).to_be_bytes());
        out.extend((0xDC00 + (value & 0x3FF) as u16).to_be_bytes());
    }
}

/// UC_is_valid.
pub(crate) fn is_valid(value: i64) -> bool {
    (0..=0x10FFFF).contains(&value) && !(0xD800..=0xDFFF).contains(&value)
}
