// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, type1.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho, Matthias Franz, and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, t1_load.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, t1_char.c, numbers.h:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, cff.c, cff_dict.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
// Changed by TeXNova between 2026-12-17 and 2026-12-24.
//! Type 1 fonts used through TFMs, embedded as xdvipdfmx does (type1.c):
//! the PFB is converted to a bare CFF (Type 2 charstrings, subset to the
//! used codes) and written as FontFile3 /Subtype /Type1C.
//!
//! Ports type1.c (pdf_font_load_type1, get_font_attr, add_metrics,
//! write_fontfile), t1_load.c, t1_char.c and the parts of cff.c /
//! cff_dict.c / pst*.c they use, byte for byte.

mod cff;
mod charstring;
mod load;
mod pst;
mod tables;

use super::obj::{Dict, Obj};
use cff::{glyph_lookup, index_size, pack_charset, pack_index, CffDict, Encoding, Strings};
use load::EncVec;

/// A Type 1 font converted for embedding.
#[derive(Clone, Debug)]
pub(crate) struct Type1C {
    /// The uncompressed FontFile3 stream data (/Subtype /Type1C).
    pub font_file: Vec<u8>,
    /// FontName without the subset tag, e.g. "CMMI10".
    pub font_name: String,
    /// The FontDescriptor entries type1.c adds, in its order: CapHeight
    /// Ascent Descent ItalicAngle StemV Flags FontBBox CharSet. xdvipdfmx
    /// writes /Type first, /FontFile3 just before /CharSet, and /FontName
    /// last.
    pub descriptor: Dict,
    pub first_char: u8,
    pub last_char: u8,
    /// /Widths values for first_char..=last_char.
    pub widths: Vec<f64>,
    /// The effective encoding vector (the built-in one when no map
    /// encoding was given). Entries may name ".notdef".
    pub encoding: Vec<Option<String>>,
    /// The used codes after dropping those mapped to .notdef or missing
    /// glyphs.
    pub used: [bool; 256],
}

/// CFF Top/Private DICT helper: cff_dict_add + cff_dict_set of one value.
fn dict_put(dict: &mut CffDict, key: &str, value: f64) -> Result<(), String> {
    dict.add(key, 1)?;
    dict.set(key, 0, value)
}

/// t1_get_fontname (after is_pfb, as pdf_font_open_type1 checks).
pub(crate) fn font_name(pfb: &[u8]) -> Option<String> {
    if !load::is_pfb(pfb) {
        return None;
    }
    load::get_fontname(pfb).ok().flatten().map(|name| String::from_utf8_lossy(&name).into_owned())
}

const FONT_FLAG_FIXEDPITCH: i32 = 1 << 0;
const FONT_FLAG_SERIF: i32 = 1 << 1;
const FONT_FLAG_SYMBOLIC: i32 = 1 << 2;
const FONT_FLAG_ITALIC: i32 = 1 << 6;
const FONT_FLAG_SMALLCAP: i32 = 1 << 17;
const FONT_FLAG_FORCEBOLD: i32 = 1 << 18;

/// The metrics of the glyph `name` (t1char_get_metrics after
/// cff_glyph_lookup). The lookup yields GID 0 for a missing name, so the
/// C's `gid >= 0` test always passes and .notdef stands in.
fn lookup_metrics(font: &load::T1Font, name: &str) -> Result<Option<charstring::GInfo>, String> {
    let gid = usize::from(glyph_lookup(&font.charset, &font.strings, Some(name.as_bytes()))?);
    if gid < font.cstrings.len() {
        Ok(Some(charstring::get_metrics(&font.cstrings[gid], font.subrs.as_deref())?))
    } else {
        Ok(None)
    }
}

/// get_font_attr: descriptor metrics and defaultWidthX.
fn get_font_attr(font: &mut load::T1Font, fontname: &str, descriptor: &mut Dict) -> Result<(), String> {
    let mut flags = 0;
    let mut defaultwidth = 500.0;
    let nominalwidth = 0.0;
    let (mut capheight, mut ascent, mut descent);
    if font.topdict.known("FontBBox") {
        capheight = font.topdict.get("FontBBox", 3)?;
        ascent = capheight;
        descent = font.topdict.get("FontBBox", 1)?;
    } else {
        capheight = 680.0;
        ascent = 690.0;
        descent = -190.0;
    }
    let stemv = if font.private.known("StdVW") { font.private.get("StdVW", 0)? } else { 88.0 };
    let italicangle = if font.topdict.known("ItalicAngle") {
        let angle = font.topdict.get("ItalicAngle", 0)?;
        if angle != 0.0 {
            flags |= FONT_FLAG_ITALIC;
        }
        angle
    } else {
        0.0
    };
    if let Some(gm) = lookup_metrics(font, "space")? {
        defaultwidth = gm.wx;
    }
    for name in ["H", "P", "Pi", "Rho"] {
        if let Some(gm) = lookup_metrics(font, name)? {
            capheight = gm.bbox.ury;
            break;
        }
    }
    for name in ["p", "q", "mu", "eta"] {
        if let Some(gm) = lookup_metrics(font, name)? {
            descent = gm.bbox.lly;
            break;
        }
    }
    for name in ["b", "h", "lambda"] {
        if let Some(gm) = lookup_metrics(font, name)? {
            ascent = gm.bbox.ury;
            break;
        }
    }
    if defaultwidth != 0.0 {
        dict_put(&mut font.private, "defaultWidthX", defaultwidth)?;
    }
    if nominalwidth != 0.0 {
        dict_put(&mut font.private, "nominalWidthX", nominalwidth)?;
    }
    if font.private.known("ForceBold") && font.private.get("ForceBold", 0)? != 0.0 {
        flags |= FONT_FLAG_FORCEBOLD;
    }
    if font.private.known("IsFixedPitch") && font.private.get("IsFixedPitch", 0)? != 0.0 {
        flags |= FONT_FLAG_FIXEDPITCH;
    }
    if !fontname.contains("Sans") {
        flags |= FONT_FLAG_SERIF;
    }
    if fontname.contains("Caps") {
        flags |= FONT_FLAG_SMALLCAP;
    }
    flags |= FONT_FLAG_SYMBOLIC;
    descriptor.set("CapHeight", Obj::Num(capheight));
    descriptor.set("Ascent", Obj::Num(ascent));
    descriptor.set("Descent", Obj::Num(descent));
    descriptor.set("ItalicAngle", Obj::Num(italicangle));
    descriptor.set("StemV", Obj::Num(stemv));
    descriptor.set("Flags", Obj::Num(f64::from(flags)));
    Ok(())
}

/// ROUND (numbers.h).
fn round_to(n: f64, acc: f64) -> f64 {
    (n / acc + 0.5).floor() * acc
}

/// The state pdf_font_load_type1 builds after conversion.
struct Converted {
    font: load::T1Font,
    encoding: Encoding,
    num_glyphs: usize,
    widths: Vec<f64>,
}

/// add_metrics: FontBBox, /Widths, /FirstChar, /LastChar.
fn add_metrics(
    conv: &Converted,
    enc_vec: &EncVec,
    used: &[bool; 256],
    descriptor: &mut Dict,
) -> Result<(u8, u8, Vec<f64>), String> {
    let font = &conv.font;
    if !font.topdict.known("FontBBox") {
        return Err("No FontBBox?".into());
    }
    let scaling = if font.topdict.known("FontMatrix") { 1000.0 * font.topdict.get("FontMatrix", 0)? } else { 1.0 };
    let mut bbox = Vec::new();
    for i in 0..4 {
        bbox.push(Obj::Num(round_to(font.topdict.get("FontBBox", i)?, 1.0)));
    }
    descriptor.set("FontBBox", Obj::Array(bbox));
    if conv.num_glyphs <= 1 {
        // This must be an error.
        return Ok((0, 0, vec![0.0]));
    }
    let mut norm_widths = [0.0f64; 256];
    let (mut firstchar, mut lastchar) = (255usize, 0usize);
    for code in 0..256 {
        if used[code] {
            firstchar = firstchar.min(code);
            lastchar = lastchar.max(code);
            let gid = glyph_lookup(&font.charset, &font.strings, enc_vec[code].as_deref())?;
            norm_widths[code] = scaling * conv.widths[usize::from(gid)];
        }
    }
    if firstchar > lastchar {
        return Err("No glyphs actually used???".into());
    }
    // pdf_check_tfm_widths only warns.
    let widths = (firstchar..=lastchar)
        .map(|code| if used[code] { round_to(norm_widths[code], 0.1) } else { 0.0 })
        .collect();
    Ok((firstchar as u8, lastchar as u8, widths))
}

/// write_fontfile: the bare CFF, in CFF spec order.
fn write_fontfile(conv: &mut Converted) -> Result<Vec<u8>, String> {
    let font = &mut conv.font;
    // Force existence of Encoding.
    for key in ["CharStrings", "charset", "Encoding"] {
        if !font.topdict.known(key) {
            font.topdict.add(key, 1)?;
        }
    }
    let private = font.private.pack();
    // Private dict is required (but may have size 0).
    if !font.topdict.known("Private") {
        font.topdict.add("Private", 2)?;
    }
    // Offsets are always 5-byte integers, so the Top DICT size is fixed.
    let topdict_size = index_size(&[font.topdict.pack()]);

    let mut out = vec![1, 0, 4, 4]; // cff_put_header
    pack_index(&[font.name.clone()], &mut out);
    let topdict_offset = out.len();
    let base = topdict_offset + topdict_size;
    let mut body = Vec::new();
    pack_index(font.strings.string.as_deref().unwrap_or(&[]), &mut body);
    pack_index(&[], &mut body); // Global Subrs
    font.topdict.set("Encoding", 0, (base + body.len()) as f64)?;
    conv.encoding.pack(&mut body);
    font.topdict.set("charset", 0, (base + body.len()) as f64)?;
    pack_charset(&font.charset, &mut body);
    font.topdict.set("CharStrings", 0, (base + body.len()) as f64)?;
    pack_index(&font.cstrings, &mut body);
    if !private.is_empty() {
        font.topdict.set("Private", 1, (base + body.len()) as f64)?;
        font.topdict.set("Private", 0, private.len() as f64)?;
        body.extend_from_slice(&private);
    }
    pack_index(&[font.topdict.pack()], &mut out);
    debug_assert_eq!(out.len(), base);
    out.extend_from_slice(&body);
    Ok(out)
}

const MAX_GLYPHS: usize = 1024;

/// pdf_font_load_type1: converts `pfb` for the codes in `used`.
///
/// `encoding` is a map-file encoding vector (None = the font's built-in
/// encoding); `tag` is the six-letter subset tag.
pub(crate) fn load(
    pfb: &[u8],
    encoding: Option<&[Option<String>]>,
    used: &[bool; 256],
    tag: &str,
) -> Result<Type1C, String> {
    // pdf_font_open_type1
    if !load::is_pfb(pfb) {
        return Err("Failed to read Type 1 font.".into());
    }
    let fontname_bytes = load::get_fontname(pfb)?.unwrap_or_default();
    let fontname = String::from_utf8_lossy(&fontname_bytes).into_owned();

    let mut builtin: Option<EncVec> = if encoding.is_none() { Some(vec![None; 256]) } else { None };
    let mut font = load::load_font(pfb, builtin.as_mut())?;
    let enc_vec: EncVec = match encoding {
        Some(map) => {
            let mut vec: EncVec = map.iter().map(|name| name.as_ref().map(|n| n.as_bytes().to_vec())).collect();
            vec.resize(256, None);
            vec
        }
        None => builtin.unwrap_or_else(|| vec![None; 256]),
    };

    // cff_set_name(fullname)
    let mut fullname = format!("{tag:>6}+").into_bytes();
    fullname.extend_from_slice(&fontname_bytes);
    if fullname.len() > 127 {
        return Err("FontName string length too large...".into());
    }
    font.name = fullname;

    let mut descriptor = Dict::new();
    get_font_attr(&mut font, &fontname, &mut descriptor)?;
    let defaultwidth = if font.private.known("defaultWidthX") { font.private.get("defaultWidthX", 0)? } else { 0.0 };
    let nominalwidth = if font.private.known("nominalWidthX") { font.private.get("nominalWidthX", 0)? } else { 0.0 };

    // Create CFF encoding, charset, sort glyphs.
    let mut used = *used;
    let mut gid_map: Vec<u16> = Vec::new();
    let mut encoding_cff = Encoding { format: 1, ..Encoding::default() };
    let mut charset: Vec<u16> = Vec::new();
    let mut pdfcharset: Vec<u8> = Vec::new();
    let notdef = glyph_lookup(&font.charset, &font.strings, Some(b".notdef"))?;
    gid_map.push(notdef);
    let mut prev: i32 = -2;
    for code in 0..256usize {
        if !used[code] {
            continue;
        }
        let glyph = enc_vec[code].as_deref();
        if glyph == Some(&b".notdef"[..]) {
            // Character mapped to .notdef used in font.
            used[code] = false;
            continue;
        }
        let gid = glyph_lookup(&font.charset, &font.strings, glyph)?;
        if gid < 1 || usize::from(gid) >= font.cstrings.len() {
            // Glyph missing in font.
            used[code] = false;
            continue;
        }
        let glyph = glyph.unwrap_or_default();
        let duplicate = (0..code).find(|&d| used[d] && enc_vec[d].as_deref() == Some(glyph));
        let sid = font.strings.add(glyph, true);
        if let Some(duplicate) = duplicate {
            encoding_cff.supps.push((duplicate as u8, sid));
        } else {
            gid_map.push(gid);
            charset.push(sid);
            if code as i32 != prev + 1 {
                encoding_cff.ranges.push((code as u8, 0));
            } else if let Some(last) = encoding_cff.ranges.last_mut() {
                last.1 += 1;
            }
            prev = code as i32;
            pdfcharset.push(b'/');
            pdfcharset.extend_from_slice(glyph);
        }
        if gid_map.len() > MAX_GLYPHS {
            return Err("Too many glyphs.".into());
        }
    }
    if !encoding_cff.supps.is_empty() {
        encoding_cff.format |= 0x80;
    }

    // Convert the charstrings; seac may add glyphs (with standard names).
    let mut cstrings: Vec<Vec<u8>> = Vec::new();
    let mut widths: Vec<f64> = Vec::new();
    let mut gid = 0;
    while gid < gid_map.len() {
        let gid_orig = usize::from(gid_map[gid]);
        let src = font.cstrings.get(gid_orig).map(Vec::as_slice).unwrap_or(&[]);
        let (data, gm) = charstring::convert_charstring(src, font.subrs.as_deref(), defaultwidth, nominalwidth)?;
        cstrings.push(data);
        widths.resize(gid + 1, 0.0);
        if gm.use_seac {
            // achar and bchar must be standard strings; they need not be
            // encoded. A missing one looks up as .notdef (GID 0).
            for code in [gm.seac.achar, gm.seac.bchar] {
                let name = load::standard_glyph(code);
                let component = glyph_lookup(&font.charset, &font.strings, Some(name.as_bytes()))?;
                if !gid_map.contains(&component) {
                    gid_map.push(component);
                    charset.push(Strings::get_seac_sid(name.as_bytes()));
                    pdfcharset.push(b'/');
                    pdfcharset.extend_from_slice(name.as_bytes());
                }
            }
        }
        widths[gid] = gm.wx;
        gid += 1;
    }
    let num_glyphs = gid_map.len();
    font.subrs = None;
    font.cstrings = cstrings;
    font.charset = charset;

    // Now we can update the String Index.
    font.topdict.update(&mut font.strings)?;
    font.private.update(&mut font.strings)?;
    font.strings.update();

    let mut conv = Converted { font, encoding: encoding_cff, num_glyphs, widths };
    let (first_char, last_char, widths) = add_metrics(&conv, &enc_vec, &used, &mut descriptor)?;
    let font_file = write_fontfile(&mut conv)?;
    // pdf_check_version(2, 0) < 0: CharSet for PDF before 2.0.
    descriptor.set("CharSet", Obj::Str(pdfcharset));

    Ok(Type1C {
        font_file,
        font_name: fontname,
        descriptor,
        first_char,
        last_char,
        widths,
        encoding: enc_vec.iter().map(|name| name.as_ref().map(|n| String::from_utf8_lossy(n).into_owned())).collect(),
        used,
    })
}

#[cfg(test)]
mod tests {
    use super::super::obj::{write_obj, Dict, Obj};
    use super::*;
    use std::path::{Path, PathBuf};

    fn fixture_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xdv/t1")
    }

    fn kpsewhich(name: &str) -> Option<PathBuf> {
        let out = std::process::Command::new("kpsewhich").arg(name).output().ok()?;
        let path = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }

    fn serialize(obj: &Obj) -> String {
        let mut out = Vec::new();
        let mut line = 0;
        write_obj(&mut out, &mut line, obj);
        // The reference objects are written without line breaks.
        String::from_utf8_lossy(&out).replace('\n', " ")
    }

    /// Converts one reference font and compares it byte for byte;
    /// Ok(false) when the PFB is not installed.
    fn check(test: &str, fixture: &str) -> Result<bool, String> {
        let dir = fixture_dir();
        let text = std::fs::read_to_string(dir.join(format!("{fixture}.txt"))).map_err(|e| e.to_string())?;
        let lines: Vec<&str> = text.lines().collect();
        let (name, tag) = (lines[0], lines[1]);
        let mut used = [false; 256];
        for code in lines[2].split_whitespace() {
            used[code.parse::<usize>().unwrap()] = true;
        }
        let nums: Vec<u32> = lines[3].split_whitespace().map(|n| n.parse().unwrap()).collect();
        let (first, last, ff_ref) = (nums[0], nums[1], nums[2]);
        let (ref_widths, ref_descriptor) = (lines[4], lines[5]);
        let reference = std::fs::read(dir.join(format!("{fixture}.cff"))).map_err(|e| e.to_string())?;

        let Some(path) = kpsewhich(&format!("{name}.pfb")).or_else(|| kpsewhich(&format!("{}.pfb", name.to_lowercase())))
        else {
            crate::ntpf_tests::skipped(test, &format!("{fixture}: {name}.pfb was not found"));
            return Ok(false);
        };
        let pfb = std::fs::read(path).map_err(|e| e.to_string())?;
        assert_eq!(font_name(&pfb).as_deref(), Some(name));
        // An optional 7th line names the map file's encoding (.enc).
        let encoding = match lines.get(6) {
            Some(enc) => {
                let Some(path) = kpsewhich(enc) else {
                    crate::ntpf_tests::skipped(test, &format!("{fixture}: {enc} was not found"));
                    return Ok(false);
                };
                Some(read_enc(&std::fs::read(path).map_err(|e| e.to_string())?))
            }
            None => None,
        };
        let font = load(&pfb, encoding.as_deref(), &used, tag)?;

        if font.font_file != reference {
            let at = font.font_file.iter().zip(&reference).position(|(a, b)| a != b);
            return Err(format!(
                "{fixture}: FontFile3 differs (ours {} bytes, reference {} bytes, first difference at {:?})",
                font.font_file.len(),
                reference.len(),
                at
            ));
        }
        assert_eq!((u32::from(font.first_char), u32::from(font.last_char)), (first, last), "{fixture}");
        let widths = serialize(&Obj::Array(font.widths.iter().map(|&w| Obj::Num(w)).collect()));
        assert_eq!(widths, ref_widths, "{fixture}: Widths");

        let mut descriptor = Dict::new();
        descriptor.set("Type", Obj::name("FontDescriptor"));
        for (key, value) in &font.descriptor.0 {
            if key == b"CharSet" {
                descriptor.set("FontFile3", Obj::Ref(ff_ref));
            }
            descriptor.set_bytes(key, value.clone());
        }
        descriptor.set("FontName", Obj::name(&format!("{tag}+{name}")));
        assert_eq!(serialize(&Obj::Dict(descriptor)), ref_descriptor, "{fixture}: FontDescriptor");
        Ok(true)
    }

    /// The 256 glyph names of a dvips .enc file (`/Name [ /a /b ... ] def`).
    fn read_enc(data: &[u8]) -> Vec<Option<String>> {
        let mut pos = 0;
        let mut names = Vec::new();
        let mut inside = false;
        while let Some(tok) = pst::get_token(data, &mut pos).unwrap() {
            match tok {
                pst::Tok::Mark => inside = true,
                pst::Tok::Name(name) if inside => names.push(Some(String::from_utf8(name).unwrap())),
                tok if inside && tok.is_op("]") => break,
                _ => {}
            }
        }
        assert_eq!(names.len(), 256);
        names
    }

    fn check_all(test: &str, prefix: &str) {
        let mut names: Vec<String> = std::fs::read_dir(fixture_dir())
            .unwrap()
            .filter_map(|entry| {
                let name = entry.ok()?.file_name().into_string().ok()?;
                let stem = name.strip_suffix(".txt")?;
                stem.starts_with(prefix).then(|| stem.to_string())
            })
            .collect();
        names.sort();
        assert!(!names.is_empty());
        let mut failures = Vec::new();
        for name in &names {
            match check(test, name) {
                Ok(_) => {}
                Err(err) => failures.push(err),
            }
        }
        assert!(failures.is_empty(), "{} of {} fonts differ:\n{}", failures.len(), names.len(), failures.join("\n"));
    }

    #[test]
    #[ignore = "needs TeX Live PFBs"]
    fn matches_xdvipdfmx_fam() {
        check_all("matches_xdvipdfmx_fam", "fam-");
    }

    #[test]
    #[ignore = "needs TeX Live PFBs"]
    fn matches_xdvipdfmx_lipschitz() {
        check_all("matches_xdvipdfmx_lipschitz", "lip-");
    }

    #[test]
    #[ignore = "needs TeX Live PFBs"]
    fn matches_xdvipdfmx_shen() {
        check_all("matches_xdvipdfmx_shen", "shen-");
    }

    /// Codes mapped to .notdef or to glyphs the font lacks are dropped
    /// from `used` and leave the output untouched.
    #[test]
    #[ignore = "needs TeX Live PFBs"]
    fn drops_notdef_and_missing_codes() {
        let Some(path) = kpsewhich("cmmi10.pfb") else { return };
        let pfb = std::fs::read(path).unwrap();
        let mut used = [false; 256];
        for code in [97, 102, 122] {
            used[code] = true;
        }
        let plain = load(&pfb, None, &used, "KUQJFB").unwrap();
        let mut encoding = plain.encoding.clone();
        encoding[100] = Some("nosuchglyph".into());
        encoding[101] = Some(".notdef".into());
        used[100] = true;
        used[101] = true;
        let dropped = load(&pfb, Some(&encoding), &used, "KUQJFB").unwrap();
        assert!(!dropped.used[100] && !dropped.used[101] && dropped.used[97]);
        assert_eq!(dropped.font_file, plain.font_file);
        assert_eq!(dropped.widths, plain.widths);
        assert_eq!(dropped.descriptor, plain.descriptor);
        assert_eq!((dropped.first_char, dropped.last_char), (97, 122));
    }

    /// ClearSans-Bold through a map-file encoding (clr_zxbkm4.enc): seac
    /// accents (components appended to the charset), a non-default
    /// FontMatrix, ForceBold, and a duplicated code (hyphen at 45 and 127,
    /// an Encoding supplement).
    #[test]
    #[ignore = "needs TeX Live PFBs"]
    fn matches_xdvipdfmx_seac_map_encoding() {
        check_all("matches_xdvipdfmx_seac_map_encoding", "seac-");
    }
}
