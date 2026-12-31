// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, tt_cmap.c, tt_gsub.c, cmap_write.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
// Changed by TeXNova between 2026-12-17 and 2026-12-31.
//! ToUnicode CMaps: xdvipdfmx's reverse lookup of an OpenType font's cmap,
//! GSUB and glyph names (tt_cmap.c otf_create_ToUnicode_stream, tt_gsub.c
//! otl_gsub_add_ToUnicode), and the CMap writer (cmap_write.c).

use super::agl::{encode_utf16, is_valid, GlyphList};
use super::sfnt::{u16_at, u32_at, Sfnt};
use super::UsedGlyphs;

/// A ToUnicode CMap stream (CMap_create_stream) for `(code, UTF-16BE)`
/// pairs with codes of `code_len` bytes.
pub(crate) fn cmap_stream(name: &str, code_len: usize, mut mappings: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    mappings.sort_by_key(|(code, _)| *code);
    mappings.dedup_by_key(|(code, _)| *code);
    let mut out = String::new();
    out.push_str("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n");
    out.push_str(&format!("/CMapName /{name} def\n/CMapType 2 def\n"));
    out.push_str("/CIDSystemInfo <<\n  /Registry (Adobe)\n  /Ordering (UCS)\n  /Supplement 0\n>> def\n");
    if code_len == 1 {
        out.push_str("1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
    } else {
        out.push_str("1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
    }
    // write_map (cmap_write.c): per table of last bytes, single mappings
    // in bfchar blocks of up to 100, runs of three or more in bfrange.
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02X}")).collect::<String>();
    let mut chars = String::new();
    let mut count = 0;
    let flush = |out: &mut String, chars: &mut String, count: &mut usize| {
        out.push_str(&format!("{count} beginbfchar\n"));
        out.push_str(chars);
        out.push_str("endbfchar\n");
        chars.clear();
        *count = 0;
    };
    let prefixes: Vec<Option<u8>> = if code_len == 1 { vec![None] } else { (0..=255u8).map(Some).collect() };
    for prefix in prefixes {
        let mut table: Vec<Option<&[u8]>> = vec![None; 256];
        for (code, value) in &mappings {
            if code_len == 1 || Some((code >> 8) as u8) == prefix {
                table[(code & 0xff) as usize] = Some(value);
            }
        }
        let head: Vec<u8> = prefix.into_iter().collect();
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        let mut c = 0;
        while c < 256 {
            if let Some(value) = table[c] {
                // block_count
                let n = value.len().saturating_sub(1);
                let mut run = 0;
                let mut d = c + 1;
                while d < 256 {
                    match (table[d - 1], table[d]) {
                        (Some(prev), Some(next))
                            if prev.len() == next.len()
                                && !next.is_empty()
                                && prev[..n] == next[..n]
                                && prev[n] < 255
                                && prev[n] + 1 == next[n] =>
                        {
                            run += 1;
                        }
                        _ => break,
                    }
                    d += 1;
                }
                if run >= 2 {
                    blocks.push((c, run));
                    c += run;
                } else {
                    chars.push_str(&format!("<{}{:02X}> <{}>\n", hex(&head), c, hex(value)));
                    count += 1;
                }
            }
            if count >= 100 {
                flush(&mut out, &mut chars, &mut count);
            }
            c += 1;
        }
        if !blocks.is_empty() {
            if count > 0 {
                flush(&mut out, &mut chars, &mut count);
            }
            out.push_str(&format!("{} beginbfrange\n", blocks.len()));
            for (start, run) in blocks {
                let value = table[start].unwrap_or_default();
                out.push_str(&format!("<{0}{1:02X}> <{0}{2:02X}> <{3}>\n", hex(&head), start, start + run, hex(value)));
            }
            out.push_str("endbfrange\n");
        }
    }
    if count > 0 {
        flush(&mut out, &mut chars, &mut count);
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out.into_bytes()
}

fn is_pua_or_presentation(uni: u32) -> bool {
    (0x2E80..=0x2EF3).contains(&uni)
        || (0x2F00..=0x2FD5).contains(&uni)
        || (0xE000..=0xF8FF).contains(&uni)
        || (0xFB00..=0xFB4F).contains(&uni)
        || (0xF900..=0xFAFF).contains(&uni)
        || (0x2F800..=0x2FA1F).contains(&uni)
        || (0xF0000..=0xFFFFD).contains(&uni)
        || (0x100000..=0x10FFFD).contains(&uni)
        || uni == 0x00AD
}

/// The presentation forms for vertical text: Vertical Forms and CJK
/// Compatibility Forms.
fn is_vertical_form(uni: u32) -> bool {
    (0xFE10..=0xFE19).contains(&uni) || (0xFE30..=0xFE4F).contains(&uni)
}

/// The cmap subtable otf_create_ToUnicode_stream uses: the first of
/// (3,10), (0,3), (0,0), (3,1), (0,1) in format 4 or 12.
fn find_cmap<'a>(font: &Sfnt<'a>) -> Option<(u16, &'a [u8])> {
    let table = font.data.get(font.find(b"cmap")?.offset..)?;
    let count = usize::from(u16_at(table, 2)?);
    // TL 2026's xdvipdfmx also takes Unicode full-repertoire (0, 4) subtables,
    // which the reference sources here predate.
    for (platform, encoding) in [(3, 10), (0, 4), (0, 3), (0, 0), (3, 1), (0, 1)] {
        for i in 0..count {
            let at = 4 + 8 * i;
            if u16_at(table, at)? == platform && u16_at(table, at + 2)? == encoding {
                let sub = table.get(u32_at(table, at + 4)? as usize..)?;
                let format = u16_at(sub, 0)?;
                if format == 4 || format == 12 {
                    return Some((format, sub));
                }
                break;
            }
        }
    }
    None
}

/// create_inverse_cmap4 and create_inverse_cmap12. Unlike TL 2026's
/// xdvipdfmx, a vertical form does not take a glyph from an ordinary
/// character: Songti TC and Kaiti TC have one glyph for U+3002 and U+FE12, and
/// copied text would have the latter. The forms stay in `base`, not in
/// `extra`: a glyph only they reach is theirs before GSUB is asked, which
/// would give it the character of the horizontal glyph.
fn inverse_cmap(format: u16, sub: &[u8], num_glyphs: usize, base: &mut [i64], extra: &mut [i64]) -> Option<()> {
    let mut put = |gid: usize, ch: u32| {
        if gid < num_glyphs {
            if is_pua_or_presentation(ch) {
                extra[gid] = i64::from(ch);
            } else if !(is_vertical_form(ch) && is_valid(base[gid]) && !is_vertical_form(base[gid] as u32)) {
                base[gid] = i64::from(ch);
            }
        }
    };
    if format == 4 {
        let seg_count = usize::from(u16_at(sub, 6)? / 2);
        let end_at = 14;
        let start_at = end_at + 2 * seg_count + 2;
        let delta_at = start_at + 2 * seg_count;
        let range_at = delta_at + 2 * seg_count;
        let glyphs_at = range_at + 2 * seg_count;
        for i in 0..seg_count {
            let c0 = u16_at(sub, start_at + 2 * i)?;
            let c1 = u16_at(sub, end_at + 2 * i)?;
            let delta = u16_at(sub, delta_at + 2 * i)?;
            let range = u16_at(sub, range_at + 2 * i)?;
            let d = (range / 2).wrapping_sub((seg_count - i) as u16);
            if c1 < c0 {
                continue;
            }
            for j in 0..=(c1 - c0) {
                let ch = c0.wrapping_add(j);
                let gid = if range == 0 {
                    ch.wrapping_add(delta)
                } else if c0 == 0xffff && c1 == 0xffff && range == 0xffff {
                    0
                } else {
                    let index = usize::from(j.wrapping_add(d));
                    u16_at(sub, glyphs_at + 2 * index).unwrap_or(0).wrapping_add(delta)
                };
                put(usize::from(gid), u32::from(ch));
            }
        }
    } else {
        let groups = u32_at(sub, 12)? as usize;
        for i in 0..groups {
            let at = 16 + 12 * i;
            let start = u32_at(sub, at)?;
            let end = u32_at(sub, at + 4)?;
            let first = u32_at(sub, at + 8)?;
            if end < start || end - start > 0x10FFFF {
                continue;
            }
            for ch in start..=end {
                put(((first + ch - start) & 0xffff) as usize, ch);
            }
        }
    }
    Some(())
}

/// What the reverse lookup needs to know about the font besides its
/// tables.
pub(crate) struct GlyphInfo<'n> {
    /// GID to CID (the identity unless a CID-keyed CFF's charset).
    pub gid_to_cid: Vec<u16>,
    /// A non-CID CFF's glyph names.
    pub cff_name: Option<&'n dyn Fn(u16) -> Option<String>>,
}

/// otf_create_ToUnicode_stream for an Identity-ordered font: None when no
/// glyph maps.
pub(crate) fn native(font: &Sfnt<'_>, name: &str, used: &UsedGlyphs, info: &GlyphInfo<'_>, agl: Option<&GlyphList>) -> Option<Vec<u8>> {
    let (format, sub) = find_cmap(font)?;
    let num_glyphs = usize::from(font.metrics()?.num_glyphs);
    let mut base = vec![-1i64; num_glyphs];
    let mut extra = vec![-1i64; num_glyphs];
    inverse_cmap(format, sub, num_glyphs, &mut base, &mut extra)?;
    let cid_of = |gid: usize| info.gid_to_cid.get(gid).copied().unwrap_or(gid as u16);
    let mut remaining = used.clone();
    let mut mappings: Vec<(u32, Vec<u8>)> = Vec::new();
    let add = |remaining: &mut UsedGlyphs, mappings: &mut Vec<(u32, Vec<u8>)>, cid: u16, text: Vec<u8>| {
        mappings.push((u32::from(cid), text));
        remaining.remove(cid);
    };
    for gid in 0..num_glyphs {
        let cid = cid_of(gid);
        if remaining.contains(cid) && is_valid(base[gid]) {
            let mut text = Vec::new();
            encode_utf16(base[gid] as u32, &mut text);
            add(&mut remaining, &mut mappings, cid, text);
        }
    }
    // otl_gsub_add_ToUnicode.
    let gsub = Gsub::read(font);
    if let Some(gsub) = &gsub {
        let valid = |gid: usize| -> Option<u32> {
            let value = if is_valid(*base.get(gid)?) { base[gid] } else { *extra.get(gid)? };
            is_valid(value).then_some(value as u32)
        };
        for lookup in gsub.lookups() {
            for (kind, table) in lookup {
                match kind {
                    1 => {
                        for (gid, sub_gid) in single_pairs(table, num_glyphs) {
                            if usize::from(sub_gid) >= num_glyphs || usize::from(gid) >= num_glyphs {
                                continue;
                            }
                            let cid = cid_of(usize::from(sub_gid));
                            if remaining.contains(cid) {
                                if let Some(ch) = [base[usize::from(gid)], extra[usize::from(gid)]].into_iter().find(|&ch| is_valid(ch)) {
                                    let mut text = Vec::new();
                                    encode_utf16(ch as u32, &mut text);
                                    add(&mut remaining, &mut mappings, cid, text);
                                }
                            }
                        }
                    }
                    3 => {
                        for (gid, alternates) in alternate_sets(table, num_glyphs) {
                            for sub_gid in alternates {
                                if usize::from(sub_gid) >= num_glyphs || usize::from(gid) >= num_glyphs {
                                    continue;
                                }
                                let cid = cid_of(usize::from(sub_gid));
                                if remaining.contains(cid) {
                                    if let Some(ch) = [base[usize::from(gid)], extra[usize::from(gid)]].into_iter().find(|&ch| is_valid(ch)) {
                                        let mut text = Vec::new();
                                        encode_utf16(ch as u32, &mut text);
                                        add(&mut remaining, &mut mappings, cid, text);
                                    }
                                }
                            }
                        }
                    }
                    4 => {
                        for (first, ligatures) in ligature_sets(table, num_glyphs) {
                            for (lig_gid, components) in ligatures {
                                if usize::from(lig_gid) >= num_glyphs {
                                    continue;
                                }
                                let cid = cid_of(usize::from(lig_gid));
                                if !remaining.contains(cid) {
                                    continue;
                                }
                                let chars: Option<Vec<u32>> =
                                    std::iter::once(first).chain(components).map(|gid| valid(usize::from(gid))).collect();
                                if let Some(chars) = chars {
                                    let mut text = Vec::new();
                                    for ch in chars {
                                        encode_utf16(ch, &mut text);
                                    }
                                    add(&mut remaining, &mut mappings, cid, text);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    // add_ToUnicode_via_glyph_name.
    if let Some(agl) = agl {
        let post = font.table(b"post").and_then(super::post::GlyphNames::read);
        for gid in 0..num_glyphs {
            let cid = cid_of(gid);
            if !remaining.contains(cid) {
                continue;
            }
            let name = post
                .as_ref()
                .and_then(|post| post.get(gid).map(str::to_owned))
                .or_else(|| info.cff_name.and_then(|name| name(gid as u16)));
            if let Some(unicodes) = name.and_then(|name| agl.unicodes(&name)).filter(|unicodes| !unicodes.is_empty()) {
                let mut text = Vec::new();
                for value in unicodes {
                    encode_utf16(value, &mut text);
                }
                add(&mut remaining, &mut mappings, cid, text);
            }
        }
    }
    for gid in 0..num_glyphs {
        let cid = cid_of(gid);
        if remaining.contains(cid) && is_valid(extra[gid]) {
            let mut text = Vec::new();
            encode_utf16(extra[gid] as u32, &mut text);
            add(&mut remaining, &mut mappings, cid, text);
        }
    }
    (!mappings.is_empty()).then(|| cmap_stream(&format!("{name}-UTF16"), 2, mappings))
}

/// The GSUB lookups otl_gsub_add_feat(\"*\", \"*\", \"*\") reads: every
/// feature some script or language system names, in feature order.
struct Gsub<'a> {
    data: &'a [u8],
    features: Vec<usize>,
    lookup_list: usize,
}

impl<'a> Gsub<'a> {
    fn read(font: &Sfnt<'a>) -> Option<Self> {
        let table = font.find(b"GSUB")?;
        let data: &'a [u8] = font.data.get(table.offset..table.offset.checked_add(table.length)?)?;
        let scripts = usize::from(u16_at(data, 4)?);
        let feature_list = usize::from(u16_at(data, 6)?);
        let lookup_list = usize::from(u16_at(data, 8)?);
        let mut enabled = vec![false; 65536];
        let mut mark = |langsys: usize, required: bool| -> Option<()> {
            let req = u16_at(data, langsys + 2)?;
            if required && req != 0xFFFF {
                enabled[usize::from(req)] = true;
            }
            let count = usize::from(u16_at(data, langsys + 4)?);
            for i in 0..count {
                enabled[usize::from(u16_at(data, langsys + 6 + 2 * i)?)] = true;
            }
            Some(())
        };
        let script_count = usize::from(u16_at(data, scripts)?);
        for s in 0..script_count {
            let script = scripts + usize::from(u16_at(data, scripts + 2 + 6 * s + 4)?);
            let default = usize::from(u16_at(data, script)?);
            if default != 0 {
                mark(script + default, false);
            }
            let langs = usize::from(u16_at(data, script + 2)?);
            for l in 0..langs {
                let offset = usize::from(u16_at(data, script + 4 + 6 * l + 4)?);
                mark(script + offset, true);
            }
        }
        let feature_count = usize::from(u16_at(data, feature_list)?);
        let features = (0..feature_count)
            .filter(|&i| enabled[i])
            .filter_map(|i| Some(feature_list + usize::from(u16_at(data, feature_list + 2 + 6 * i + 4)?)))
            .collect();
        Some(Self { data, features, lookup_list })
    }

    /// Each enabled feature's lookups: per lookup, its (type, subtable)
    /// pairs, extension subtables resolved.
    fn lookups(&self) -> Vec<Vec<(u16, &'a [u8])>> {
        let data = self.data;
        let mut out = Vec::new();
        for &feature in &self.features {
            let count = u16_at(data, feature + 2).unwrap_or(0);
            for i in 0..usize::from(count) {
                let Some(index) = u16_at(data, feature + 4 + 2 * i) else { continue };
                let Some(lookup) = u16_at(data, self.lookup_list + 2 + 2 * usize::from(index)).map(|offset| self.lookup_list + usize::from(offset)) else {
                    continue;
                };
                let kind = u16_at(data, lookup).unwrap_or(0);
                let subtables = u16_at(data, lookup + 4).unwrap_or(0);
                let mut list = Vec::new();
                for s in 0..usize::from(subtables) {
                    let Some(offset) = u16_at(data, lookup + 6 + 2 * s) else { continue };
                    let at = lookup + usize::from(offset);
                    let Some(table) = data.get(at..) else { continue };
                    if kind == 7 {
                        let (Some(real), Some(ext)) = (u16_at(table, 2), u32_at(table, 4)) else { continue };
                        if let Some(table) = data.get(at + ext as usize..) {
                            list.push((real, table));
                        }
                    } else {
                        list.push((kind, table));
                    }
                }
                if matches!(kind, 1 | 3 | 4 | 7) {
                    out.push(list);
                }
            }
        }
        out
    }
}

/// A Coverage table's glyphs with their coverage indices, in table order.
fn coverage(table: &[u8], offset: usize, num_glyphs: usize) -> Vec<(u16, usize)> {
    let Some(cov) = table.get(offset..) else { return Vec::new() };
    let mut out = Vec::new();
    match u16_at(cov, 0) {
        Some(1) => {
            let count = u16_at(cov, 2).unwrap_or(0);
            for i in 0..usize::from(count) {
                if let Some(gid) = u16_at(cov, 4 + 2 * i) {
                    out.push((gid, i));
                }
            }
        }
        Some(2) => {
            let count = u16_at(cov, 2).unwrap_or(0);
            for i in 0..usize::from(count) {
                let at = 4 + 6 * i;
                let (Some(start), Some(end), Some(index)) = (u16_at(cov, at), u16_at(cov, at + 2), u16_at(cov, at + 4)) else { continue };
                let mut gid = start;
                while gid <= end && usize::from(gid) < num_glyphs {
                    out.push((gid, usize::from(index) + usize::from(gid - start)));
                    if gid == u16::MAX {
                        break;
                    }
                    gid += 1;
                }
            }
        }
        _ => {}
    }
    out
}

fn single_pairs(table: &[u8], num_glyphs: usize) -> Vec<(u16, u16)> {
    let format = u16_at(table, 0).unwrap_or(0);
    let cov = coverage(table, usize::from(u16_at(table, 2).unwrap_or(0)), num_glyphs);
    match format {
        1 => {
            let delta = u16_at(table, 4).unwrap_or(0);
            cov.into_iter().map(|(gid, _)| (gid, gid.wrapping_add(delta))).collect()
        }
        2 => {
            let count = usize::from(u16_at(table, 4).unwrap_or(0));
            cov.into_iter()
                .filter(|&(_, index)| index < count)
                .filter_map(|(gid, index)| Some((gid, u16_at(table, 6 + 2 * index)?)))
                .collect()
        }
        _ => Vec::new(),
    }
}

fn alternate_sets(table: &[u8], num_glyphs: usize) -> Vec<(u16, Vec<u16>)> {
    if u16_at(table, 0) != Some(1) {
        return Vec::new();
    }
    let cov = coverage(table, usize::from(u16_at(table, 2).unwrap_or(0)), num_glyphs);
    let count = usize::from(u16_at(table, 4).unwrap_or(0));
    cov.into_iter()
        .filter(|&(gid, index)| index < count && usize::from(gid) < num_glyphs)
        .filter_map(|(gid, index)| {
            let set = usize::from(u16_at(table, 6 + 2 * index)?);
            let n = usize::from(u16_at(table, set)?);
            Some((gid, (0..n).filter_map(|i| u16_at(table, set + 2 + 2 * i)).collect()))
        })
        .collect()
}

fn ligature_sets(table: &[u8], num_glyphs: usize) -> Vec<(u16, Vec<(u16, Vec<u16>)>)> {
    if u16_at(table, 0) != Some(1) {
        return Vec::new();
    }
    let cov = coverage(table, usize::from(u16_at(table, 2).unwrap_or(0)), num_glyphs);
    let count = usize::from(u16_at(table, 4).unwrap_or(0));
    cov.into_iter()
        .filter(|&(gid, index)| index < count && usize::from(gid) < num_glyphs)
        .filter_map(|(gid, index)| {
            let set = usize::from(u16_at(table, 6 + 2 * index)?);
            let n = usize::from(u16_at(table, set)?);
            let ligatures = (0..n)
                .filter_map(|i| {
                    let lig = set + usize::from(u16_at(table, set + 2 + 2 * i)?);
                    let glyph = u16_at(table, lig)?;
                    let comps = usize::from(u16_at(table, lig + 2)?);
                    let components = (0..comps.saturating_sub(1)).filter_map(|c| u16_at(table, lig + 4 + 2 * c)).collect();
                    Some((glyph, components))
                })
                .collect();
            Some((gid, ligatures))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font of six glyphs, with A as glyph 1 in its cmap, without GSUB.
    fn font(post: &[u8]) -> Vec<u8> {
        // Format 4: A, and the end.
        font_with(&[0, 1, 3, 1, 0, 12, 4, 32, 0, 4, 4, 1, 0, 0x41, 0xFFFF, 0, 0x41, 0xFFFF, 1u16.wrapping_sub(0x41), 1, 0, 0], post)
    }

    /// The same with this cmap.
    fn font_with(cmap: &[u16], post: &[u8]) -> Vec<u8> {
        font_with_gsub(cmap, post, &[])
    }

    /// The same with this GSUB table too, unless it is empty.
    fn font_with_gsub(cmap: &[u16], post: &[u8], gsub: &[u16]) -> Vec<u8> {
        let words = |words: &[u16]| -> Vec<u8> { words.iter().flat_map(|word| word.to_be_bytes()).collect() };
        let mut maxp = vec![0; 32];
        maxp[1] = 1;
        maxp[5] = 6;
        let mut tables =
            vec![(b"cmap", words(cmap)), (b"head", vec![0; 54]), (b"hhea", vec![0; 36]), (b"maxp", maxp), (b"post", post.to_vec())];
        if !gsub.is_empty() {
            tables.insert(0, (b"GSUB", words(gsub)));
        }
        let mut out = words(&[0, 1, tables.len() as u16, 0, 0, 0]);
        out[..4].copy_from_slice(&[0, 1, 0, 0]);
        let mut at = 12 + 16 * tables.len();
        for (tag, data) in &tables {
            out.extend_from_slice(*tag);
            out.extend([0, at as u32, data.len() as u32].iter().flat_map(|word| word.to_be_bytes()));
            at += data.len();
        }
        out.extend(tables.into_iter().flat_map(|(_, data)| data));
        out
    }

    /// A font of Helvetica Neue's shape: one subtable (0, 1) of format 4,
    /// the ligatures behind an idRangeOffset. Names go before the codes of
    /// presentation forms, so a wrong name would win.
    #[test]
    fn ligatures_of_a_unicode_1_1_cmap() {
        let mut cmap = vec![0, 1, 0, 1, 0, 12, 4, 50, 0, 6, 4, 1, 2];
        cmap.extend([0x41, 0xFB04, 0xFFFF, 0, 0x41, 0xFB00, 0xFFFF]);
        cmap.extend([1u16.wrapping_sub(0x41), 0, 1, 0, 4, 0]);
        // ff, fi, no fl, ffi, ffl.
        cmap.extend([3, 2, 0, 4, 5]);
        let mut post = vec![0; 32];
        post[1] = 2;
        // Glyph 1 is A, 2 the standard name fi, 3 to 5 the last strings.
        for word in [6u16, 0, 36, 192, 261, 262, 263] {
            post.extend_from_slice(&word.to_be_bytes());
        }
        for name in ["one", "two", "afii10017", "uniFB00", "uniFB03", "uniFB04"] {
            post.push(name.len() as u8);
            post.extend_from_slice(name.as_bytes());
        }
        let agl = GlyphList::new(&["one;0031\ntwo;0032\nafii10017;0410\nfi;FB01\n"]);
        let used = (1..6).fold(UsedGlyphs::new(), |mut used, gid| {
            used.insert(gid);
            used
        });
        // By the names, and without names by the cmap.
        for format in [2, 3] {
            post[1] = format;
            let font = font_with(&cmap, &post);
            let info = GlyphInfo { gid_to_cid: Vec::new(), cff_name: None };
            let text = String::from_utf8(native(&Sfnt::open(&font, 0).unwrap(), "F", &used, &info, Some(&agl)).unwrap()).unwrap();
            for line in ["<0001> <0041>", "<0002> <FB01>", "<0003> <FB00>", "<0004> <FB03>", "<0005> <FB04>"] {
                let range = line == "<0004> <FB03>" || line == "<0005> <FB04>";
                assert!(text.contains(line) || (range && text.contains("<0004> <0005> <FB03>")), "{format}: {line}: {text}");
            }
        }
    }

    /// Glyphs that only the post table names take the name its index gives,
    /// not the string of the glyph's number.
    #[test]
    fn glyph_names_of_the_post_table() {
        let agl = GlyphList::new(&["one;0031\ntwo;0032\nthree;0033\nfour;0034\nB;0042\n"]);
        let used = (1..6).fold(UsedGlyphs::new(), |mut used, gid| {
            used.insert(gid);
            used
        });
        let text = |post: &[u8]| {
            let font = font(post);
            let info = GlyphInfo { gid_to_cid: Vec::new(), cff_name: None };
            let cmap = native(&Sfnt::open(&font, 0).unwrap(), "F", &used, &info, Some(&agl)).unwrap();
            let cmap = String::from_utf8(cmap).unwrap();
            let lines = cmap.lines().filter(|line| line.starts_with("<000") && !line.ends_with("<FFFF>")).map(str::to_owned);
            lines.collect::<Vec<String>>()
        };
        let mut post = vec![0; 32];
        post[1] = 2;
        // Glyph 1 is A by the cmap; 2 one_two, 3 B, 4 three, 5 four.
        for word in [6u16, 0, 261, 260, 37, 259, 258] {
            post.extend_from_slice(&word.to_be_bytes());
        }
        for name in ["four", "three", "one_two", "x"] {
            post.push(name.len() as u8);
            post.extend_from_slice(name.as_bytes());
        }
        assert_eq!(text(&post), ["<0001> <0041>", "<0002> <00310032>", "<0003> <0042>", "<0004> <0033>", "<0005> <0034>"]);
        // No names, or a table cut off: only what the cmap has.
        post[1] = 3;
        assert_eq!(text(&post), ["<0001> <0041>"]);
        post[1] = 2;
        assert_eq!(text(&post[..40]), ["<0001> <0041>"]);
        assert_eq!(text(&post[..32]), ["<0001> <0041>"]);
    }

    /// The text of each glyph of a font with these (character, glyph) pairs,
    /// in this order in its cmap, by a subtable of format 4 or 12.
    fn texts(format: u16, pairs: &[(u16, u16)]) -> Vec<String> {
        texts_with_gsub(format, pairs, &[])
    }

    fn texts_with_gsub(format: u16, pairs: &[(u16, u16)], gsub: &[u16]) -> Vec<String> {
        let mut sub: Vec<u16>;
        if format == 4 {
            let ends = || pairs.iter().map(|&(ch, _)| ch).chain([0xFFFF]);
            let count = pairs.len() as u16 + 1;
            sub = vec![4, 16 + 8 * count, 0, 2 * count, 0, 0, 0];
            sub.extend(ends());
            sub.push(0);
            sub.extend(ends());
            sub.extend(pairs.iter().map(|&(ch, gid)| gid.wrapping_sub(ch)).chain([1]));
            sub.extend((0..count).map(|_| 0));
        } else {
            sub = vec![12, 0, 0, 16 + 12 * pairs.len() as u16, 0, 0, 0, pairs.len() as u16];
            sub.extend(pairs.iter().flat_map(|&(ch, gid)| [0, ch, 0, ch, 0, gid]));
        }
        let mut cmap = vec![0, 1, 0, 3, 0, 12];
        cmap.extend(sub);
        let mut post = vec![0; 32];
        post[1] = 3;
        let font = font_with_gsub(&cmap, &post, gsub);
        let used = (1..6).fold(UsedGlyphs::new(), |mut used, gid| {
            used.insert(gid);
            used
        });
        let info = GlyphInfo { gid_to_cid: Vec::new(), cff_name: None };
        let make = || native(&Sfnt::open(&font, 0).unwrap(), "F", &used, &info, None).unwrap();
        let text = make();
        assert_eq!(text, make());
        let text = String::from_utf8(text).unwrap();
        text.lines().filter(|line| line.starts_with("<000") && !line.ends_with("<FFFF>")).map(str::to_owned).collect()
    }

    /// Of the characters of one glyph an ordinary one is taken before a
    /// vertical form, a radical or a compatibility ideograph, wherever they
    /// stand in the cmap; a glyph that only such a one reaches keeps it.
    #[test]
    fn ordinary_characters_before_compatibility_ones() {
        // Glyph 1 is the full stop's, 2 one a vertical form alone has, 3 to 5
        // those of a bracket, a radical and a compatibility ideograph.
        let mut pairs =
            vec![(0x2F00, 4), (0x3002, 1), (0x300C, 3), (0x4E00, 4), (0x8C48, 5), (0xF900, 5), (0xFE11, 2), (0xFE12, 1), (0xFE41, 3)];
        for _ in 0..2 {
            for format in [4, 12] {
                assert_eq!(
                    texts(format, &pairs),
                    ["<0001> <3002>", "<0002> <FE11>", "<0003> <300C>", "<0004> <4E00>", "<0005> <8C48>"],
                    "{format}: {pairs:X?}"
                );
            }
            pairs.reverse();
        }
    }

    /// A bracket's glyph for vertical text keeps the vertical form that alone
    /// reaches it, though the font's vert feature leads there from the bracket.
    #[test]
    fn a_vertical_glyph_keeps_its_form() {
        let mut gsub = vec![1, 0, 10, 30, 44];
        // The default script and language, the feature vert, its one lookup.
        gsub.extend([1, 0x4446, 0x4C54, 8, 4, 0, 0, 0xFFFF, 1, 0]);
        gsub.extend([1, 0x7665, 0x7274, 8, 0, 1, 0]);
        // Of type 1: glyph 1 becomes glyph 2.
        gsub.extend([1, 4, 1, 0, 1, 8, 1, 6, 1, 1, 1, 1]);
        for format in [4, 12] {
            assert_eq!(texts_with_gsub(format, &[(0x300C, 1), (0xFE41, 2)], &gsub), ["<0001> <300C>", "<0002> <FE41>"]);
            // Without a character of its own, the bracket's.
            assert_eq!(texts_with_gsub(format, &[(0x300C, 1)], &gsub), ["<0001> <300C>", "<0002> <300C>"]);
        }
    }

    /// Everything else is as in xdvipdfmx: of several ordinary characters, or
    /// of several vertical forms alone, the last in the cmap is taken.
    #[test]
    fn the_last_of_equal_characters() {
        let mut pairs = vec![(0x2026, 1), (0x22EF, 1), (0xF900, 3), (0xFE11, 2), (0xFE12, 2)];
        for wanted in [["<0001> <22EF>", "<0002> <FE12>", "<0003> <F900>"], ["<0001> <2026>", "<0002> <FE11>", "<0003> <F900>"]] {
            for format in [4, 12] {
                assert_eq!(texts(format, &pairs), wanted, "{format}: {pairs:X?}");
            }
            pairs.reverse();
        }
    }
}
