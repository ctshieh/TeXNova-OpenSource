// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, cidtype2.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//   dvipdfmx, tt_glyf.c, sfnt.h:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
// Changed by TeXNova between 2026-12-17 and 2026-12-18.
//! TrueType glyph subsets as CIDFontType2 with Identity ordering
//! (cidtype2.c CIDFont_type2_dofont, tt_glyf.c tt_build_tables).

use super::obj::{Dict, Obj};
use super::sfnt::{i16_at, pdf_unit, u16_at, u32_at, Sfnt};
use super::UsedGlyphs;

const REQUIRED: [(&[u8; 4], bool); 11] = [
    (b"OS/2", false),
    (b"head", true),
    (b"hhea", true),
    (b"loca", true),
    (b"maxp", true),
    (b"name", true),
    (b"glyf", true),
    (b"hmtx", true),
    (b"fpgm", false),
    (b"cvt ", false),
    (b"prep", false),
];

struct GlyphDesc {
    gid: u16,
    ogid: u16,
    advw: u16,
    lsb: i16,
    data: Vec<u8>,
}

/// What a CIDFontType2 needs from the subset: the FontFile2 program, the
/// default and listed widths, and the CIDSet.
pub(crate) struct Subset {
    pub font_file: Vec<u8>,
    pub dw: f64,
    pub w: Option<Obj>,
    pub cid_set: Vec<u8>,
}

/// tt_build_tables and the parts of CIDFont_type2_dofont after it, for
/// glyph_ordering (CID = GID).
pub(crate) fn subset(font: &Sfnt<'_>, used: &UsedGlyphs) -> Option<Subset> {
    let mut sfont = font.clone();
    let metrics = sfont.metrics()?;
    let num_glyphs = metrics.num_glyphs;
    let emsize = metrics.units_per_em;
    let hmtx = sfont.long_metrics(b"hmtx", num_glyphs, metrics.long_hor_metrics)?;
    let loca = sfont.table(b"loca")?;
    let location = |gid: usize| -> Option<usize> {
        Some(if metrics.index_to_loc == 0 { 2 * usize::from(u16_at(loca, 2 * gid)?) } else { u32_at(loca, 4 * gid)? as usize })
    };
    let glyf = sfont.table(b"glyf")?;
    // tt_build_init + tt_add_glyph for each used CID.
    let mut slots = vec![false; 65536];
    let mut gd: Vec<GlyphDesc> = Vec::new();
    let mut last_gid = 0u16;
    let add = |gd: &mut Vec<GlyphDesc>, slots: &mut Vec<bool>, ogid: u16, gid: u16, last_gid: &mut u16| {
        if !slots[usize::from(gid)] {
            gd.push(GlyphDesc { gid, ogid, advw: 0, lsb: 0, data: Vec::new() });
            slots[usize::from(gid)] = true;
        }
        *last_gid = (*last_gid).max(gid);
    };
    add(&mut gd, &mut slots, 0, 0, &mut last_gid);
    let last_cid = used.last().unwrap_or(0);
    for cid in used.iter().filter(|&cid| cid >= 1) {
        add(&mut gd, &mut slots, cid, cid, &mut last_gid);
    }
    let mut w_stat = vec![0u32; usize::from(emsize) + 2];
    let mut i = 0;
    while i < gd.len() {
        let gid = gd[i].ogid;
        if gid >= num_glyphs {
            return None;
        }
        let loc = location(usize::from(gid))?;
        let len = location(usize::from(gid) + 1)?.checked_sub(loc)?;
        let (advw, lsb) = hmtx[usize::from(gid)];
        gd[i].advw = advw;
        gd[i].lsb = lsb;
        if advw <= emsize {
            w_stat[usize::from(advw)] += 1;
        } else {
            w_stat[usize::from(emsize) + 1] += 1;
        }
        if len == 0 {
            i += 1;
            continue;
        }
        if len < 10 {
            return None;
        }
        let mut data = glyf.get(loc..loc + len)?.to_vec();
        if i16_at(&data, 0)? < 0 {
            // Renumber the components of a composite glyph.
            let mut p = 10;
            loop {
                let flags = u16_at(&data, p)?;
                let cgid = u16_at(&data, p + 2)?;
                if cgid >= num_glyphs {
                    return None;
                }
                let new_gid = match gd.iter().find(|desc| desc.ogid == cgid).map(|desc| desc.gid) {
                    Some(found) if found != 0 => found,
                    _ => {
                        let slot = slots.iter().position(|used| !used)? as u16;
                        add(&mut gd, &mut slots, cgid, slot, &mut last_gid);
                        slot
                    }
                };
                data[p + 2..p + 4].copy_from_slice(&new_gid.to_be_bytes());
                p += 4;
                p += if flags & 1 != 0 { 4 } else { 2 };
                if flags & 8 != 0 {
                    p += 2;
                } else if flags & 64 != 0 {
                    p += 4;
                } else if flags & 128 != 0 {
                    p += 8;
                }
                if flags & 32 == 0 {
                    break;
                }
            }
        }
        gd[i].data = data;
        i += 1;
    }
    let mut dw = gd[0].advw;
    let mut max_count = -1i64;
    for (width, &count) in w_stat.iter().enumerate().take(usize::from(emsize) + 1) {
        if i64::from(count) > max_count {
            max_count = i64::from(count);
            dw = width as u16;
        }
    }
    gd.sort_by_key(|desc| desc.gid);
    let last_advw = gd.last()?.advw;
    let mut long_metrics = None;
    let mut glyf_size = 0usize;
    for desc in gd.iter().rev() {
        glyf_size += desc.data.len().next_multiple_of(4);
        if long_metrics.is_none() && last_advw != desc.advw {
            long_metrics = Some(desc.gid + 2);
        }
    }
    let long_metrics = long_metrics.unwrap_or(1);
    let short_loca = glyf_size < 0x20000;
    let mut hmtx_out = Vec::new();
    let mut loca_out = Vec::new();
    let mut glyf_out = Vec::with_capacity(glyf_size);
    let put_loca = |loca_out: &mut Vec<u8>, offset: usize| {
        if short_loca {
            loca_out.extend(((offset / 2) as u16).to_be_bytes());
        } else {
            loca_out.extend((offset as u32).to_be_bytes());
        }
    };
    let mut prev = 0u16;
    for desc in &gd {
        let gap = i32::from(desc.gid) - i32::from(prev) - 1;
        for j in 1..=gap {
            let gid = i32::from(prev) + j;
            if gid == i32::from(long_metrics) - 1 {
                hmtx_out.extend(last_advw.to_be_bytes());
            } else if gid < i32::from(long_metrics) {
                hmtx_out.extend(0u16.to_be_bytes());
            }
            hmtx_out.extend(0i16.to_be_bytes());
            put_loca(&mut loca_out, glyf_out.len());
        }
        if desc.gid < long_metrics {
            hmtx_out.extend(desc.advw.to_be_bytes());
        }
        hmtx_out.extend(desc.lsb.to_be_bytes());
        put_loca(&mut loca_out, glyf_out.len());
        glyf_out.extend_from_slice(&desc.data);
        glyf_out.resize(glyf_out.len().next_multiple_of(4), 0);
        prev = desc.gid;
    }
    put_loca(&mut loca_out, glyf_out.len());
    sfont.set_table(b"hmtx", hmtx_out);
    sfont.set_table(b"loca", loca_out);
    sfont.set_table(b"glyf", glyf_out);
    let mut maxp = sfont.table(b"maxp")?.to_vec();
    maxp[4..6].copy_from_slice(&(last_gid + 1).to_be_bytes());
    maxp.resize(32, 0);
    let mut hhea = sfont.table(b"hhea")?.get(..36)?.to_vec();
    hhea[34..36].copy_from_slice(&long_metrics.to_be_bytes());
    let mut head = sfont.table(b"head")?.get(..54)?.to_vec();
    head[8..12].copy_from_slice(&0u32.to_be_bytes());
    head[50..52].copy_from_slice(&i16::from(!short_loca).to_be_bytes());
    sfont.set_table(b"maxp", maxp);
    sfont.set_table(b"hhea", hhea);
    sfont.set_table(b"head", head);

    // add_TTCIDHMetrics.
    let unit = |value: u16| pdf_unit(f64::from(value), emsize);
    let dw = if dw != 0 && dw <= emsize { unit(dw) } else { unit(gd[0].advw) };
    let mut w_array: Vec<Obj> = Vec::new();
    let mut run: Option<(u16, Vec<Obj>)> = None;
    let mut prev_cid = 0u16;
    for cid in used.iter().take_while(|&cid| cid <= last_cid) {
        let idx = gd.iter().position(|desc| desc.gid == cid).unwrap_or(0);
        if cid != 0 && idx == 0 {
            continue;
        }
        let width = unit(gd[idx].advw);
        if width == dw {
            if let Some((start, widths)) = run.take() {
                w_array.push(Obj::Num(f64::from(start)));
                w_array.push(Obj::Array(widths));
            }
        } else {
            if cid != prev_cid.wrapping_add(1) {
                if let Some((start, widths)) = run.take() {
                    w_array.push(Obj::Num(f64::from(start)));
                    w_array.push(Obj::Array(widths));
                }
            }
            run.get_or_insert_with(|| (cid, Vec::new())).1.push(Obj::Num(width));
            prev_cid = cid;
        }
    }
    if let Some((start, widths)) = run.take() {
        w_array.push(Obj::Num(f64::from(start)));
        w_array.push(Obj::Array(widths));
    }
    let mut cid_set = vec![0u8; usize::from(last_gid) / 8 + 1];
    for i in 1..=usize::from(last_gid) {
        cid_set[i / 8] |= 1 << (7 - i % 8);
    }
    for (tag, must) in REQUIRED {
        if !sfont.require(tag, must) {
            return None;
        }
    }
    Some(Subset { font_file: sfont.font_file()?, dw, w: (!w_array.is_empty()).then_some(Obj::Array(w_array)), cid_set })
}

/// tt_get_fontdesc for a CID-keyed font (type 0), without FontName.
pub(crate) fn font_descriptor(font: &Sfnt<'_>) -> Option<Dict> {
    let metrics = font.metrics()?;
    font.table(b"post")?;
    let unit = |value: i16| Obj::Num(pdf_unit(f64::from(value), metrics.units_per_em));
    let mut descriptor = Dict::new();
    descriptor.set("Type", Obj::name("FontDescriptor"));
    let mut flag = 4; // SYMBOLIC
    if let Some(os2) = metrics.os2 {
        descriptor.set("Ascent", unit(os2.typo_ascender));
        descriptor.set("Descent", unit(os2.typo_descender));
        let stemv = (f64::from(os2.weight_class) / 65.0) * (f64::from(os2.weight_class) / 65.0) + 50.0;
        descriptor.set("StemV", Obj::Num(f64::from(stemv as i32)));
        if os2.version == 2 {
            descriptor.set("CapHeight", unit(os2.cap_height));
            descriptor.set("XHeight", unit(os2.x_height));
        } else {
            descriptor.set("CapHeight", unit(os2.typo_ascender));
        }
        if os2.avg_char_width != 0 {
            descriptor.set("AvgWidth", unit(os2.avg_char_width));
        }
    }
    descriptor.set(
        "FontBBox",
        Obj::Array(vec![unit(metrics.x_min), unit(metrics.y_min), unit(metrics.x_max), unit(metrics.y_max)]),
    );
    descriptor.set("ItalicAngle", Obj::Num(fixed(metrics.italic_angle)));
    if let Some(os2) = metrics.os2 {
        if os2.fs_selection & 1 != 0 {
            flag |= 1 << 6;
        }
        if os2.fs_selection & (1 << 5) != 0 {
            flag |= 1 << 18;
        }
        let class = (os2.family_class >> 8) & 0xff;
        if class != 8 {
            flag |= 1 << 1;
        }
        if class == 10 {
            flag |= 1 << 3;
        }
        if metrics.fixed_pitch {
            flag |= 1;
        }
    }
    descriptor.set("Flags", Obj::Num(f64::from(flag)));
    if let Some(os2) = metrics.os2 {
        let mut panose = vec![(os2.family_class >> 8) as u8, os2.family_class as u8];
        panose.extend_from_slice(&os2.panose);
        let mut style = Dict::new();
        style.set("Panose", Obj::Str(panose));
        descriptor.set("Style", Obj::Dict(style));
    }
    Some(descriptor)
}

/// sfnt.h's fixed(): a 16.16 value with C's truncating % and /.
pub(crate) fn fixed(value: i32) -> f64 {
    let value = i64::from(value as u32);
    (value % 0x10000) as f64 / 65536.0 + (value / 0x10000 - if value / 0x10000 > 0x7fff { 0x10000 } else { 0 }) as f64
}
