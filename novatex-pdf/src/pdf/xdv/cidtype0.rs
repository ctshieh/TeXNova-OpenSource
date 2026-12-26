// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, cidtype0.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//   dvipdfmx, cff_limits.h, tt_cmap.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
// Changed by TeXNova between 2026-12-17 and 2026-12-24.
//! OpenType (CFF) glyph subsets as CIDFontType0 (cidtype0.c): a
//! CID-keyed CFF is subset as it is (CIDFont_type0_open,
//! CIDFont_type0_dofont); a name-keyed ("Type 1 like") CFF is turned into
//! a CID-keyed one with Adobe-Identity-0 ordering, CID = GID
//! (CIDFont_type0_open_from_t1c, CIDFont_type0_t1cdofont).

use super::cff::{
    CffDict, CffFont, CffIndex, Charsets, FdSelect, CFF_DEFAULTWIDTHX_DEFAULT, CFF_NOMINALWIDTHX_DEFAULT,
};
use super::cs_type2::copy_charstring;
use super::obj::{Dict, Obj};
use super::sfnt::{i16_at, pdf_unit, u16_at, Sfnt};
use super::truetype::font_descriptor;
use super::UsedGlyphs;

/// CS_STR_LEN_MAX of cff_limits.h.
const CS_STR_LEN_MAX: u32 = 65536;
/// 'OTTO': SFNT_TYPE_POSTSCRIPT.
const SFNT_POSTSCRIPT: u32 = 0x4f54_544f;

/// What the CIDFontType0 of a subset needs.
pub(crate) struct CidType0 {
    /// The CIDs asked for that the font does not have.
    pub missing: Vec<u16>,
    /// The uncompressed FontFile3 (/Subtype /CIDFontType0C) bytes.
    pub font_file: Vec<u8>,
    /// CIDFont /BaseFont and FontDescriptor /FontName without the subset
    /// tag: the font's CFF name (cff_get_name). The CFF Name INDEX of the
    /// subset holds this untagged name too.
    pub base_font: String,
    /// CIDFont entries other than /Type /Subtype /BaseFont
    /// /FontDescriptor, in xdvipdfmx's order: /CIDSystemInfo, /DW, /W
    /// (an array; xdvipdfmx writes it as an indirect object), then /DW2
    /// and /W2 (indirect too) when vertical.
    pub cid_font: Dict,
    /// Where /FontDescriptor goes among the `cid_font` entries: 2 (after
    /// /CIDSystemInfo /DW) for a CID-keyed CFF, 1 (after /CIDSystemInfo,
    /// before /DW) for a name-keyed one.
    pub descriptor_at: usize,
    /// FontDescriptor entries other than /Type /FontName /FontFile3
    /// /CIDSet, in order.
    pub descriptor: Dict,
    /// The CIDSet stream bytes (written for PDF versions before 2.0).
    pub cid_set: Option<Vec<u8>>,
}

/// The face's "CFF " table offset, where xdvipdfmx would read it: a
/// collection face or an 'OTTO' font.
fn open_face(face: &[u8], index: u32) -> Option<(Sfnt<'_>, usize)> {
    let sfnt = Sfnt::open(face, index)?;
    if !sfnt.collection && sfnt.version != SFNT_POSTSCRIPT {
        return None;
    }
    let offset = sfnt.table_pos(b"CFF ");
    (offset != 0).then_some((sfnt, offset))
}

/// tt_get_fontdesc (type 0) and whether the license lets the font be
/// embedded, as CIDFont_type0_open reads it; /Type removed.
fn get_fontdesc(sfnt: &Sfnt<'_>) -> Option<(Dict, bool)> {
    let metrics = sfnt.metrics()?;
    let mut descriptor = font_descriptor(sfnt)?;
    let fs_type = metrics.os2.map_or(0, |os2| os2.fs_type);
    // ignore_font_license is off by default.
    let embed = fs_type == 0 || fs_type & 0x0008 != 0 || fs_type & 0x0004 != 0;
    if metrics.os2.is_none() {
        // tt_read_os2__table's stand-in values when there is no OS/2.
        let unit = |value: f64| Obj::Num(pdf_unit(value, metrics.units_per_em));
        let mut full = Dict::new();
        full.set("Type", Obj::name("FontDescriptor"));
        full.set("Ascent", unit(880.0));
        full.set("Descent", unit(-120.0));
        full.set("StemV", Obj::Num(f64::from(((400.0 / 65.0) * (400.0 / 65.0) + 50.0) as i32)));
        full.set("CapHeight", unit(880.0));
        for key in ["FontBBox", "ItalicAngle"] {
            full.set(key, descriptor.get(key)?.clone());
        }
        // SYMBOLIC | SERIF (sFamilyClass 0), FIXEDWIDTH from post.
        full.set("Flags", Obj::Num(f64::from(4 | 2 | i32::from(metrics.fixed_pitch))));
        let mut style = Dict::new();
        style.set("Panose", Obj::Str(vec![0; 12]));
        full.set("Style", Obj::Dict(style));
        descriptor = full;
    }
    descriptor.remove("Type");
    Some((descriptor, embed))
}

fn cid_system_info(registry: &str, ordering: &str, supplement: i32) -> Obj {
    let mut csi = Dict::new();
    csi.set("Registry", Obj::Str(registry.chars().map(|c| c as u32 as u8).collect()));
    csi.set("Ordering", Obj::Str(ordering.chars().map(|c| c as u32 as u8).collect()));
    csi.set("Supplement", Obj::Num(f64::from(supplement)));
    Obj::Dict(csi)
}

/// Subsets the CFF face `index` of `face` for the codes `used` (CIDs for
/// a CID-keyed CFF, GIDs otherwise) with the subset tag `tag`; `vertical`
/// adds /DW2 and /W2. None where xdvipdfmx fails, or where it would not
/// embed the font (license).
pub(crate) fn subset(face: &[u8], index: u32, used: &UsedGlyphs, tag: &str, vertical: bool) -> Option<CidType0> {
    let _ = tag; // The tag is only in /BaseFont and /FontName, which the caller writes.
    let (sfnt, offset) = open_face(face, index)?;
    let cff = CffFont::open(face, offset, 0)?;
    if cff.is_cid() {
        cid_dofont(&sfnt, cff, used, vertical)
    } else {
        t1c_dofont(&sfnt, cff, used, vertical)
    }
}

/// CIDFont_type0_open and CIDFont_type0_dofont: a CID-keyed CFF.
fn cid_dofont(sfnt: &Sfnt<'_>, mut cff: CffFont<'_>, used: &UsedGlyphs, vertical: bool) -> Option<CidType0> {
    let fontname = cff.get_name()?;
    let registry = cff.get_string(cff.topdict.get("ROS", 0)? as u16)?;
    let ordering = cff.get_string(cff.topdict.get("ROS", 1)? as u16)?;
    let supplement = cff.topdict.get("ROS", 2)? as i32;
    let (descriptor, embed) = get_fontdesc(sfnt)?;
    if !embed {
        return None;
    }
    let mut cid_font = Dict::new();
    cid_font.set("CIDSystemInfo", cid_system_info(&registry, &ordering, supplement));
    cid_font.set("DW", Obj::Num(1000.0));

    let mut used = used.clone();
    cff.read_charsets()?;
    let mut cid_to_gid = vec![0u16; 65536];
    used.insert(0);
    let mut missing = Vec::new();
    let mut last_cid = 0u16;
    let mut num_glyphs = 0u16;
    let cids: Vec<u16> = used.iter().collect();
    for cid in cids {
        let gid = cff.charsets_lookup(cid)?;
        if cid != 0 && gid == 0 {
            // "Glyph for CID missing in font."
            used.remove(cid);
            missing.push(cid);
            continue;
        }
        cid_to_gid[usize::from(cid)] = gid;
        last_cid = cid;
        num_glyphs += 1;
    }
    add_cid_metrics(sfnt, &mut cid_font, &cid_to_gid, last_cid, vertical)?;

    cff.read_fdselect()?;
    cff.read_fdarray()?;
    cff.read_private()?;
    cff.read_subrs()?;
    let (idx, base) = cff.charstrings_header()?;
    if idx.count < 2 {
        return None;
    }
    let mut glyphs: Vec<u16> = Vec::with_capacity(usize::from(num_glyphs));
    let mut ranges: Vec<(u16, u8)> = Vec::new();
    let mut charstrings = CffIndex { count: num_glyphs, offset: Vec::with_capacity(usize::from(num_glyphs) + 1), data: Vec::new() };
    let mut prev_fd: i32 = -1;
    let mut gid = 0u16;
    for cid in 0..=last_cid {
        if !used.contains(cid) {
            continue;
        }
        let gid_org = cid_to_gid[usize::from(cid)];
        let start = *idx.offset.get(usize::from(gid_org))?;
        let end = *idx.offset.get(usize::from(gid_org) + 1)?;
        let size = end.checked_sub(start)?;
        if size > CS_STR_LEN_MAX {
            return None;
        }
        charstrings.offset.push(charstrings.data.len() as u32 + 1);
        let at = base + start as usize - 1;
        let src = face_slice(cff.data, at, size as usize)?;
        let fd = cff.fdselect_lookup(gid_org)?;
        let subr = cff.subrs.get(usize::from(fd))?.as_ref();
        copy_charstring(&mut charstrings.data, src, cff.gsubr.as_ref(), subr, 0.0, 0.0)?;
        if cid > 0 && gid_org > 0 {
            glyphs.push(cid);
        }
        if i32::from(fd) != prev_fd {
            ranges.push((gid, fd));
            prev_fd = i32::from(fd);
        }
        gid += 1;
    }
    if gid != num_glyphs {
        return None;
    }
    charstrings.offset.push(charstrings.data.len() as u32 + 1);
    cff.num_glyphs = num_glyphs;
    cff.cstrings = Some(charstrings);
    cff.charsets = Some(Charsets::Format0(glyphs));
    cff.fdselect = Some(FdSelect::Format3(ranges));
    cff.gsubr = Some(CffIndex::new(0));
    for fd in 0..usize::from(cff.num_fds) {
        if let Some(subr) = cff.subrs.get_mut(fd) {
            *subr = None;
        }
        if let Some(Some(private)) = cff.private.as_mut().and_then(|private| private.get_mut(fd)) {
            private.remove("Subrs");
        }
    }
    let font_file = write_fontfile(&mut cff, &fontname)?;
    Some(CidType0 {
        missing,
        font_file,
        base_font: fontname,
        cid_font,
        descriptor_at: 2,
        descriptor,
        cid_set: Some(cid_set(&used, last_cid)),
    })
}

/// CIDFont_type0_open_from_t1c and CIDFont_type0_t1cdofont: a
/// name-keyed CFF made CID-keyed.
fn t1c_dofont(sfnt: &Sfnt<'_>, mut cff: CffFont<'_>, used: &UsedGlyphs, vertical: bool) -> Option<CidType0> {
    let fontname = cff.get_name()?;
    let (mut descriptor, embed) = get_fontdesc(sfnt)?;
    if !embed {
        // "Can't embed font due to font license": the font fails.
        return None;
    }
    let mut cid_font = Dict::new();
    cid_font.set("CIDSystemInfo", cid_system_info("Adobe", "Identity", 0));

    cff.read_private()?;
    cff.read_subrs()?;
    let private0 = cff.private.as_ref()?.first()?.clone();
    if let Some(private) = &private0 {
        if private.known("StdVW") {
            descriptor.set("StemV", Obj::Num(private.get("StdVW", 0)?));
        }
    }
    let default_width = match &private0 {
        Some(private) if private.known("defaultWidthX") => private.get("defaultWidthX", 0)?,
        _ => CFF_DEFAULTWIDTHX_DEFAULT,
    };
    let nominal_width = match &private0 {
        Some(private) if private.known("nominalWidthX") => private.get("nominalWidthX", 0)?,
        _ => CFF_NOMINALWIDTHX_DEFAULT,
    };

    let mut used = used.clone();
    used.insert(0);
    let mut num_glyphs = 0u16;
    let mut last_cid = 0u16;
    let scanned = (usize::from(cff.num_glyphs) + 7) / 8 * 8;
    for cid in used.iter().take_while(|&cid| usize::from(cid) < scanned) {
        num_glyphs += 1;
        last_cid = cid;
    }

    cff.fdselect = Some(FdSelect::Format3(vec![(0, 0)]));
    let missing = used.iter().filter(|&cid| usize::from(cid) >= scanned).collect();
    let glyphs: Vec<u16> = used.iter().take_while(|&cid| cid <= last_cid).skip(1).collect();
    cff.charsets = Some(Charsets::Format0(glyphs));

    cff.topdict.add("CIDCount", 1)?;
    cff.topdict.set("CIDCount", 0, f64::from(last_cid) + 1.0)?;

    let mut fdarray = CffDict::new();
    fdarray.add("FontName", 1)?;
    // FIXME in C: "Skip XXXXXX+" of a name that has no tag.
    let short: String = fontname.chars().skip(7).collect();
    let sid = cff.add_string(&short, true);
    fdarray.set("FontName", 0, f64::from(sid))?;
    fdarray.add("Private", 2)?;
    fdarray.set("Private", 0, 0.0)?;
    cff.fdarray = Some(vec![Some(fdarray)]);
    cff.topdict.add("FDArray", 1)?;
    cff.topdict.set("FDArray", 0, 0.0)?;
    cff.topdict.add("FDSelect", 1)?;
    cff.topdict.set("FDSelect", 0, 0.0)?;
    for key in ["UniqueID", "XUID", "Private", "Encoding"] {
        cff.topdict.remove(key);
    }

    let (idx, base) = cff.charstrings_header()?;
    if idx.count < 2 {
        return None;
    }
    let mut charstrings = CffIndex { count: num_glyphs, offset: Vec::with_capacity(usize::from(num_glyphs) + 1), data: Vec::new() };
    let mut gid = 0u16;
    for cid in 0..=last_cid {
        if !used.contains(cid) {
            continue;
        }
        let start = *idx.offset.get(usize::from(cid))?;
        let end = *idx.offset.get(usize::from(cid) + 1)?;
        let size = end.checked_sub(start)?;
        if size > CS_STR_LEN_MAX {
            return None;
        }
        charstrings.offset.push(charstrings.data.len() as u32 + 1);
        let src = face_slice(cff.data, base + start as usize - 1, size as usize)?;
        let subr = cff.subrs.first()?.as_ref();
        copy_charstring(&mut charstrings.data, src, cff.gsubr.as_ref(), subr, default_width, nominal_width)?;
        gid += 1;
    }
    if gid != num_glyphs {
        return None;
    }
    charstrings.offset.push(charstrings.data.len() as u32 + 1);
    cff.num_glyphs = num_glyphs;
    cff.cstrings = Some(charstrings);
    cff.gsubr = Some(CffIndex::new(0));
    if let Some(subr) = cff.subrs.first_mut() {
        *subr = None;
    }
    if let Some(Some(private)) = cff.private.as_mut().and_then(|private| private.first_mut()) {
        private.remove("Subrs");
    }

    cff.add_string("Adobe", true);
    cff.add_string("Identity", true);
    let mut topdict = std::mem::take(&mut cff.topdict);
    topdict.update(&mut cff)?;
    cff.topdict = topdict;
    if let Some(mut private) = cff.private.as_mut().and_then(|private| private.first_mut()).and_then(Option::take) {
        private.update(&mut cff)?;
        cff.private.as_mut()?[0] = Some(private);
    }
    cff.update_string();

    cff.topdict.add("ROS", 3)?;
    let adobe = cff.get_sid("Adobe").map_or(-1.0, f64::from);
    let identity = cff.get_sid("Identity").map_or(-1.0, f64::from);
    cff.topdict.set("ROS", 0, adobe)?;
    cff.topdict.set("ROS", 1, identity)?;
    cff.topdict.set("ROS", 2, 0.0)?;

    let font_file = write_fontfile(&mut cff, &fontname)?;

    let mut cid_to_gid = vec![0u16; usize::from(last_cid) + 1];
    for cid in used.iter().take_while(|&cid| cid <= last_cid) {
        cid_to_gid[usize::from(cid)] = cid;
    }
    add_cid_metrics(sfnt, &mut cid_font, &cid_to_gid, last_cid, vertical)?;
    Some(CidType0 {
        missing,
        font_file,
        base_font: fontname,
        cid_font,
        descriptor_at: 1,
        descriptor,
        cid_set: Some(cid_set(&used, last_cid)),
    })
}

fn face_slice(data: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    data.get(at..at.checked_add(len)?)
}

/// CIDFont_type0_add_CIDSet: the used_chars bytes up to last_cid.
fn cid_set(used: &UsedGlyphs, last_cid: u16) -> Vec<u8> {
    let mut bytes = vec![0u8; usize::from(last_cid) / 8 + 1];
    for cid in used.iter() {
        if let Some(byte) = bytes.get_mut(usize::from(cid) / 8) {
            *byte |= 1 << (7 - cid % 8);
        }
    }
    bytes
}

/// write_fontfile: the CIDFontType0C program.
fn write_fontfile(cff: &mut CffFont<'_>, fontname: &str) -> Option<Vec<u8>> {
    let num_fds = usize::from(cff.num_fds);
    for key in ["UniqueID", "XUID", "Private", "Encoding"] {
        cff.topdict.remove(key);
    }
    let topdict_len = cff.topdict.packed_len();
    let mut private_sizes = Vec::with_capacity(num_fds);
    let mut fdarray_offsets = vec![1u32];
    {
        let private = cff.private.as_ref()?;
        let fdarray = cff.fdarray.as_mut()?;
        for i in 0..num_fds {
            let mut size = 0;
            if let Some(Some(dict)) = private.get(i) {
                size = dict.packed_len();
                if size < 1 {
                    fdarray.get_mut(i)?.as_mut()?.remove("Private");
                }
            }
            private_sizes.push(size);
            let len = fdarray.get(i)?.as_ref()?.packed_len();
            fdarray_offsets.push(fdarray_offsets.last()? + len as u32);
        }
    }
    cff.set_name(fontname)?;

    let mut dest = Vec::new();
    cff.put_header(&mut dest);
    cff.name.pack(&mut dest)?;
    let topdict_offset = dest.len();
    let topdict_index = CffIndex { count: 1, offset: vec![1, topdict_len as u32 + 1], data: Vec::new() };
    dest.resize(dest.len() + topdict_index.size(), 0);
    cff.string.pack(&mut dest)?;
    cff.gsubr.as_ref()?.pack(&mut dest)?;

    cff.topdict.set("charset", 0, dest.len() as f64)?;
    cff.pack_charsets(&mut dest);
    cff.topdict.set("FDSelect", 0, dest.len() as f64)?;
    cff.pack_fdselect(&mut dest)?;
    cff.topdict.set("CharStrings", 0, dest.len() as f64)?;
    cff.cstrings.take()?.pack(&mut dest)?;

    cff.topdict.set("FDArray", 0, dest.len() as f64)?;
    let fdarray_offset = dest.len();
    let mut fdarray_index =
        CffIndex { count: num_fds as u16, offset: fdarray_offsets, data: Vec::new() };
    let fdarray_size = if num_fds > 0 { fdarray_index.size() } else { 2 };
    dest.resize(dest.len() + fdarray_size, 0);
    for (i, &size) in private_sizes.iter().enumerate() {
        let offset = dest.len();
        let private = cff.private.as_ref()?.get(i)?.clone();
        let fd = cff.fdarray.as_mut()?.get_mut(i)?.as_mut()?;
        if let Some(private) = private.filter(|_| size > 0) {
            private.pack(&mut dest);
            fd.set("Private", 0, size as f64)?;
            fd.set("Private", 1, offset as f64)?;
        }
        fd.pack(&mut fdarray_index.data);
    }
    let mut packed = Vec::new();
    fdarray_index.pack(&mut packed)?;
    dest[fdarray_offset..fdarray_offset + packed.len()].copy_from_slice(&packed);

    let mut topdict_index = topdict_index;
    cff.topdict.pack(&mut topdict_index.data);
    let mut packed = Vec::new();
    topdict_index.pack(&mut packed)?;
    dest[topdict_offset..topdict_offset + packed.len()].copy_from_slice(&packed);
    Some(dest)
}

/// add_CIDMetrics (add_CIDHMetrics, add_CIDVMetrics): /DW /W, and /DW2
/// /W2 when vertical. `cid_to_gid` holds the original GID of each used
/// CID (0 otherwise).
fn add_cid_metrics(sfnt: &Sfnt<'_>, dict: &mut Dict, cid_to_gid: &[u16], last_cid: u16, vertical: bool) -> Option<()> {
    let metrics = sfnt.metrics()?;
    let num_glyphs = metrics.num_glyphs;
    let upem = metrics.units_per_em;
    let unit = |value: f64| pdf_unit(value, upem);
    let hmtx = sfnt.long_metrics(b"hmtx", num_glyphs, metrics.long_hor_metrics)?;
    let gid_of = |cid: u16| -> Option<u16> {
        let gid = *cid_to_gid.get(usize::from(cid))?;
        (gid < num_glyphs && !(cid != 0 && gid == 0)).then_some(gid)
    };

    // add_CIDHMetrics.
    let default_advance = unit(f64::from(hmtx.first()?.0));
    let mut w_array: Vec<Obj> = Vec::new();
    let mut run: Option<Vec<Obj>> = None;
    let (mut start, mut prev) = (0i32, 0i32);
    for cid in 0..=last_cid {
        let Some(gid) = gid_of(cid) else { continue };
        let cid = i32::from(cid);
        let advance = unit(f64::from(hmtx[usize::from(gid)].0));
        if advance == default_advance {
            if let Some(widths) = run.take() {
                w_array.push(Obj::Num(f64::from(start)));
                w_array.push(Obj::Array(widths));
            }
        } else {
            if cid != prev + 1 {
                if let Some(widths) = run.take() {
                    w_array.push(Obj::Num(f64::from(start)));
                    w_array.push(Obj::Array(widths));
                }
            }
            if run.is_none() {
                start = cid;
            }
            run.get_or_insert_with(Vec::new).push(Obj::Num(advance));
            prev = cid;
        }
    }
    if let Some(widths) = run.take() {
        w_array.push(Obj::Num(f64::from(start)));
        w_array.push(Obj::Array(widths));
    }
    dict.set("DW", Obj::Num(default_advance));
    if !w_array.is_empty() {
        dict.set("W", Obj::Array(w_array));
    }
    if !vertical {
        return Some(());
    }

    // add_CIDVMetrics.
    let Some(vorg) = sfnt.table(b"VORG").filter(|_| sfnt.table_pos(b"VORG") > 0) else { return Some(()) };
    if u16_at(vorg, 0)? != 1 || u16_at(vorg, 2)? != 0 {
        return None;
    }
    let mut default_vert_origin_y = unit(f64::from(i16_at(vorg, 4)?));
    let count = usize::from(u16_at(vorg, 6)?);
    let mut vert_origins = Vec::with_capacity(count);
    for i in 0..count {
        vert_origins.push((u16_at(vorg, 8 + 4 * i)?, i16_at(vorg, 10 + 4 * i)?));
    }
    let vmtx = match sfnt.table(b"vhea").filter(|_| sfnt.table_pos(b"vhea") > 0) {
        Some(vhea) if sfnt.table_pos(b"vmtx") > 0 => Some(sfnt.long_metrics(b"vmtx", num_glyphs, u16_at(vhea, 34)?)?),
        _ => None,
    };
    let default_advance_height = if sfnt.table_pos(b"OS/2") == 0 {
        // The C test is inverted: without OS/2 it reads the stand-in
        // values 880 and -120.
        default_vert_origin_y = unit(880.0);
        unit(880.0 + 120.0)
    } else {
        1000.0
    };
    let mut w2_array: Vec<Obj> = Vec::new();
    for cid in 0..=last_cid {
        let Some(gid) = gid_of(cid) else { continue };
        let advance_height = match &vmtx {
            Some(vmtx) => unit(f64::from(vmtx[usize::from(gid)].0)),
            None => default_advance_height,
        };
        let vert_origin_x = unit(f64::from(hmtx[usize::from(gid)].0) * 0.5);
        let mut vert_origin_y = default_vert_origin_y;
        for &(glyph, origin) in vert_origins.iter().take_while(|&&(glyph, _)| gid >= glyph) {
            if gid == glyph {
                vert_origin_y = unit(f64::from(origin));
            }
        }
        if vert_origin_y != default_vert_origin_y || advance_height != default_advance_height {
            w2_array.push(Obj::Num(f64::from(cid)));
            w2_array.push(Obj::Num(f64::from(cid)));
            w2_array.push(Obj::Num(-advance_height));
            w2_array.push(Obj::Num(vert_origin_x));
            w2_array.push(Obj::Num(vert_origin_y));
        }
    }
    if default_vert_origin_y != 880.0 || default_advance_height != 1000.0 {
        dict.set("DW2", Obj::Array(vec![Obj::Num(default_vert_origin_y), Obj::Num(-default_advance_height)]));
    }
    if !w2_array.is_empty() {
        dict.set("W2", Obj::Array(w2_array));
    }
    Some(())
}

/// otf_try_load_GID_to_CID_map (tt_cmap.c, with create_GIDToCIDMap):
/// the GID-to-CID map xdvipdfmx applies to XeTeX's glyph IDs, or None
/// where it applies none (codes stay GIDs): a collection face, a
/// non-'OTTO' font, a font without "CFF ", or a name-keyed CFF.
pub(crate) fn gid_to_cid_map(face: &[u8], index: u32) -> Option<Vec<u16>> {
    let sfnt = Sfnt::open(face, index)?;
    if sfnt.collection || sfnt.version != SFNT_POSTSCRIPT {
        return None;
    }
    let num_glyphs = u16_at(sfnt.table(b"maxp")?, 4)?;
    let offset = sfnt.table_pos(b"CFF ");
    if offset == 0 {
        return None;
    }
    let mut cff = CffFont::open(face, offset, 0)?;
    if !cff.is_cid() {
        return None;
    }
    cff.read_charsets()?;
    let mut map = vec![0u16; usize::from(num_glyphs)];
    let Some(charsets) = &cff.charsets else { return Some(map) };
    let mut put = |gid: usize, cid: u16| {
        if let Some(slot) = map.get_mut(gid) {
            *slot = cid;
        }
    };
    match charsets {
        Charsets::Format0(cids) => {
            for (i, &cid) in cids.iter().enumerate() {
                put(i + 1, cid);
            }
        }
        Charsets::Format1(ranges) => {
            let mut gid = 1usize;
            for &(first, n_left) in ranges {
                let mut cid = first;
                for _ in 0..=u32::from(n_left) {
                    if gid > usize::from(num_glyphs) {
                        break;
                    }
                    put(gid, cid);
                    gid += 1;
                    cid = cid.wrapping_add(1);
                }
            }
        }
        Charsets::Format2(ranges) => {
            if ranges.len() == 1 && ranges[0].0 == 1 {
                // A "complete" CIDFont.
                for (gid, slot) in map.iter_mut().enumerate() {
                    *slot = gid as u16;
                }
            } else {
                let mut gid = 1usize;
                for &(first, n_left) in ranges {
                    let mut cid = first;
                    for _ in 0..=u32::from(n_left) {
                        if gid > usize::from(num_glyphs) {
                            break;
                        }
                        put(gid, cid);
                        gid += 1;
                        cid = cid.wrapping_add(1);
                    }
                }
            }
        }
    }
    Some(map)
}

/// For ToUnicode: the GID -> CID map xdvipdfmx applies to XeTeX's glyph
/// IDs (gid_to_cid_map, identity where it applies none), and for a
/// name-keyed CFF the glyph names by GID (cff_get_glyphname; None when
/// the charset is predefined, which xdvipdfmx cannot look up).
pub(crate) fn glyph_info(face: &[u8], index: u32) -> Option<(Vec<u16>, Option<Vec<String>>)> {
    let sfnt = Sfnt::open(face, index)?;
    let num_glyphs = u16_at(sfnt.table(b"maxp")?, 4)?;
    let map = gid_to_cid_map(face, index).unwrap_or_else(|| (0..num_glyphs).collect());
    let names = open_face(face, index).and_then(|(_, offset)| {
        let mut cff = CffFont::open(face, offset, 0)?;
        if cff.is_cid() {
            return None;
        }
        cff.read_charsets()?;
        (0..cff.num_glyphs).map(|gid| cff.glyph_name(gid)).collect::<Option<Vec<String>>>()
    });
    Some((map, names))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::xdv::obj::write_obj;
    use std::collections::HashMap;
    use std::path::Path;

    /// Fixtures extracted from xelatex/xdvipdfmx PDFs: `<key>.cff` is the
    /// reference CIDFontType0C program, `<key>.txt` the font file, name,
    /// tag, CIDSet (the used codes), object numbers and the raw
    /// (whitespace-collapsed) CIDFont, /W and FontDescriptor objects.
    const FIXTURES: [&str; 14] = [
        "lmroman10-regular",
        "lmroman12-bold",
        "lmmono10-regular",
        "lmroman10-italic",
        "lmroman7-regular",
        "lmroman10-bold",
        "lmroman6-regular",
        "lmroman8-regular",
        "lmroman17-regular",
        "lmroman9-bold",
        "lmroman9-regular",
        "notoserifcjktc-regular",
        "notoserifcjktc-bold",
        "notoserifcjktc-regular-vertical",
    ];

    fn fixture_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xdv")
    }

    fn serialize(object: &Obj) -> String {
        let mut out = Vec::new();
        let mut line = 0;
        write_obj(&mut out, &mut line, object);
        let text: String = out.iter().map(|&byte| char::from(byte)).collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The face whose PostScript (or CFF) name is `name`.
    fn face_index(data: &[u8], name: &str) -> Option<u32> {
        let count = if data.get(..4)? == b"ttcf" { u32::from_be_bytes(data.get(8..12)?.try_into().ok()?) } else { 1 };
        (0..count).find(|&index| {
            let Some(sfnt) = Sfnt::open(data, index) else { return false };
            if sfnt.ps_name().as_deref() == Some(name) {
                return true;
            }
            let offset = sfnt.table_pos(b"CFF ");
            offset != 0 && CffFont::open(data, offset, 0).and_then(|cff| cff.get_name()).as_deref() == Some(name)
        })
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    /// Returns false when the font file is not installed.
    fn check(key: &str) -> bool {
        let dir = fixture_dir();
        let text = std::fs::read(dir.join(format!("{key}.txt"))).unwrap();
        let text: String = text.iter().map(|&byte| char::from(byte)).collect();
        let fields: HashMap<&str, &str> = text.lines().filter_map(|line| line.split_once(' ').or(Some((line, "")))).collect();
        let path = match fields["font"].strip_prefix("~/") {
            Some(rest) => std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
            None => std::path::PathBuf::from(fields["font"]),
        };
        let Ok(data) = std::fs::read(&path) else {
            crate::ntpf_tests::skipped("subsets_match_xdvipdfmx", &format!("{key}: the font {} is not there", fields["font"]));
            return false;
        };
        let name = fields["name"];
        let tag = fields["tag"];
        let index = face_index(&data, name).expect("face");
        let mut used = UsedGlyphs::new();
        for code in fields["used"].split_whitespace() {
            used.insert(code.parse().unwrap());
        }
        let vertical = fields.contains_key("vertical");
        let font = subset(&data, index, &used, tag, vertical).expect("subset");
        let expected = std::fs::read(dir.join(format!("{key}.cff"))).unwrap();
        assert_eq!(font.base_font, name, "{key}: BaseFont");
        if font.font_file != expected {
            let at = font.font_file.iter().zip(&expected).position(|(a, b)| a != b);
            panic!("{key}: FontFile3 differs at {at:?} (lengths {} vs {})", font.font_file.len(), expected.len());
        }
        if let Some(cid_set) = fields.get("cidset") {
            assert_eq!(font.cid_set.as_deref(), Some(&hex(cid_set)[..]), "{key}: CIDSet");
        }
        let reference = |key: &str| fields.get(key).map(|value| value.parse::<u32>().unwrap());
        // /W.
        match (font.cid_font.get("W"), fields.get("w")) {
            (Some(w), Some(expected)) => assert_eq!(serialize(w), *expected, "{key}: W"),
            (None, None) => {}
            (w, expected) => panic!("{key}: W {:?} vs {expected:?}", w.map(serialize)),
        }
        match (font.cid_font.get("W2"), fields.get("w2")) {
            (Some(w2), Some(expected)) => assert_eq!(serialize(w2), *expected, "{key}: W2"),
            (None, None) => {}
            (w2, expected) => panic!("{key}: W2 {:?} vs {expected:?}", w2.map(serialize)),
        }
        // The CIDFont dictionary.
        let tagged = format!("{tag}+{name}");
        let mut dict = Dict::new();
        dict.set("Type", Obj::name("Font"));
        dict.set("Subtype", Obj::name("CIDFontType0"));
        dict.set("BaseFont", Obj::Name(tagged.clone().into_bytes()));
        for (i, (entry, value)) in font.cid_font.0.iter().enumerate() {
            if i == font.descriptor_at {
                dict.set("FontDescriptor", Obj::Ref(reference("fdref").unwrap()));
            }
            let value = match entry.as_slice() {
                b"W" => Obj::Ref(reference("wref").unwrap()),
                b"W2" => Obj::Ref(reference("w2ref").unwrap()),
                _ => value.clone(),
            };
            dict.set_bytes(entry, value);
        }
        if font.descriptor_at >= font.cid_font.0.len() {
            dict.set("FontDescriptor", Obj::Ref(reference("fdref").unwrap()));
        }
        assert_eq!(serialize(&Obj::Dict(dict)), fields["cidfont"], "{key}: CIDFont");
        // The FontDescriptor.
        let mut descriptor = Dict::new();
        descriptor.set("Type", Obj::name("FontDescriptor"));
        descriptor.merge(&font.descriptor);
        descriptor.set("FontName", Obj::Name(tagged.into_bytes()));
        descriptor.set("FontFile3", Obj::Ref(reference("ffref").unwrap()));
        if let Some(cid_set) = reference("csref") {
            descriptor.set("CIDSet", Obj::Ref(cid_set));
        }
        assert_eq!(serialize(&Obj::Dict(descriptor)), fields["descriptor"], "{key}: FontDescriptor");
        true
    }

    #[test]
    #[ignore = "needs the reference fonts installed"]
    fn subsets_match_xdvipdfmx() {
        let mut checked = 0;
        for key in FIXTURES {
            if check(key) {
                checked += 1;
            }
        }
        eprintln!("{checked} of {} fonts checked", FIXTURES.len());
    }

    #[test]
    #[ignore = "needs the reference fonts installed"]
    fn glyph_info_follows_otf_try_load_gid_to_cid_map() {
        let lm = "/usr/local/texlive/2026/texmf-dist/fonts/opentype/public/lm/lmroman10-regular.otf";
        if let Ok(data) = std::fs::read(lm) {
            let (map, names) = glyph_info(&data, 0).unwrap();
            assert!(gid_to_cid_map(&data, 0).is_none());
            assert!(map.iter().enumerate().all(|(gid, &cid)| gid == usize::from(cid)));
            let names = names.unwrap();
            assert_eq!(names[0], ".notdef");
            assert_eq!(names.len(), map.len());
        } else {
            crate::ntpf_tests::skipped("glyph_info_follows_otf_try_load_gid_to_cid_map", &format!("the font {lm} is not there"));
        }
        let noto = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Fonts/NotoSerifCJKtc-Regular.otf");
        if let Ok(data) = std::fs::read(&noto) {
            let (map, names) = glyph_info(&data, 0).unwrap();
            assert!(names.is_none());
            assert_eq!(Some(&map), gid_to_cid_map(&data, 0).as_ref());
            let sfnt = Sfnt::open(&data, 0).unwrap();
            let mut cff = CffFont::open(&data, sfnt.table_pos(b"CFF "), 0).unwrap();
            cff.read_charsets().unwrap();
            for gid in 1..map.len() as u16 {
                assert_eq!(cff.charsets_lookup(map[usize::from(gid)]), Some(gid));
            }
        } else {
            crate::ntpf_tests::skipped("glyph_info_follows_otf_try_load_gid_to_cid_map", "the font NotoSerifCJKtc-Regular.otf is not in ~/Library/Fonts");
        }
    }

    #[test]
    fn real_numbers_use_printf_g() {
        assert_eq!(super::super::cff::format_g(0.001, 13), "0.001");
        assert_eq!(super::super::cff::format_g(0.00001, 13), "1e-05");
        assert_eq!(super::super::cff::format_g(0.039625, 13), "0.039625");
        assert_eq!(super::super::cff::format_g(1e20, 13), "1e+20");
        assert_eq!(super::super::cff::format_g(123.5, 13), "123.5");
    }
}
