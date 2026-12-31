// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   pdfTeX, pdftoepdf.cc:
//     Copyright 1996-2024 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, mapfile.c:
//     Copyright 1996-2023 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, writefont.c:
//     Copyright 1996-2021 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, writet1.c:
//     Copyright 1996-2023 Han The Thanh <thanh@pdftex.org>
// Changed by TeXNova between 2026-12-16 and 2026-12-31.
//! pdfTeX's replacement of the Type 1 fonts embedded in an included PDF
//! page by the fonts its map file names (pdftoepdf.cc copyFont and
//! copyFontDict, mapfile.c lookup_fontmap, writefont.c's descriptor).

use std::collections::HashMap;
use std::sync::Arc;

use super::reader::{self, Dict, Obj, PdfFile};
use super::{Pdf, PdfError};

/// A map entry usable for font replacement: a Type 1 program that is
/// included, under its PostScript name.
#[derive(Clone, Debug)]
pub(crate) struct MapFont {
    pub(crate) ps_name: Vec<u8>,
    pub(crate) program: Arc<[u8]>,
    /// The map line's flags, when it gives them.
    pub(crate) flags: Option<i32>,
    /// `<file.pfb` (subset), not `<<file.pfb` (embedded whole).
    pub(crate) subset: bool,
}

/// One map line's fields (mapfile.c scan_fontmap), as far as font
/// replacement needs them.
struct MapLine<'a> {
    ps_name: Option<&'a str>,
    flags: Option<i32>,
    font_file: Option<&'a str>,
    included: bool,
    subset: bool,
    slanted_or_extended: bool,
}

fn parse_map_line(line: &str) -> Option<MapLine<'_>> {
    let line = line.trim_start();
    if line.is_empty() || line.starts_with(['%', '#', ';', '*']) {
        return None;
    }
    let mut rest = line;
    fn take_word<'a>(rest: &mut &'a str) -> &'a str {
        let text = rest.trim_start();
        let end = text.find(char::is_whitespace).unwrap_or(text.len());
        let (word, tail) = text.split_at(end);
        *rest = tail;
        word
    }
    let _tfm = take_word(&mut rest);
    let mut entry = MapLine { ps_name: None, flags: None, font_file: None, included: false, subset: true, slanted_or_extended: false };
    loop {
        let text = rest.trim_start();
        if text.is_empty() {
            break;
        }
        if let Some(special) = text.strip_prefix('"') {
            let end = special.find('"').unwrap_or(special.len());
            let words: Vec<&str> = special[..end].split_whitespace().collect();
            for pair in words.windows(2) {
                if matches!(pair[1], "SlantFont" | "ExtendFont") && pair[0].parse::<f64>().is_ok_and(|value| value != 0.0)
                {
                    entry.slanted_or_extended = true;
                }
            }
            rest = special.get(end + 1..).unwrap_or("");
            continue;
        }
        rest = text;
        let word = take_word(&mut rest);
        if let Some(file) = word.strip_prefix('<') {
            let (file, encoding) = match file.strip_prefix('[') {
                Some(file) => (file, true),
                None => match file.strip_prefix('<') {
                    Some(whole) => {
                        if !whole.ends_with(".enc") {
                            entry.subset = false;
                        }
                        (whole, false)
                    }
                    None => (file, false),
                },
            };
            if encoding || file.ends_with(".enc") {
                continue;
            }
            entry.font_file = Some(file);
            entry.included = true;
        } else if word.bytes().all(|byte| byte.is_ascii_digit()) {
            entry.flags = word.parse().ok();
        } else if entry.ps_name.is_none() {
            entry.ps_name = Some(word);
        }
    }
    Some(entry)
}

/// The fonts a job's map files make available for replacement, by
/// PostScript name: pdftex.map, then \pdfmapfile and \pdfmapline in
/// order. `read` gives a supplied file's bytes.
pub(crate) fn font_map(
    entries: &[(bool, Vec<u8>)],
    read: &dyn Fn(&[u8]) -> Option<Vec<u8>>,
) -> HashMap<Vec<u8>, (Option<i32>, Vec<u8>, bool)> {
    let mut map: HashMap<Vec<u8>, (Option<i32>, Vec<u8>, bool)> = HashMap::new();
    let apply = |text: &str, mode: u8, map: &mut HashMap<Vec<u8>, (Option<i32>, Vec<u8>, bool)>| {
        for line in text.lines() {
            let Some(entry) = parse_map_line(line) else { continue };
            let Some(ps_name) = entry.ps_name else { continue };
            let key = ps_name.as_bytes().to_vec();
            match mode {
                b'-' => {
                    map.remove(&key);
                }
                _ => {
                    let valid = entry.included
                        && !entry.slanted_or_extended
                        && entry.font_file.is_some_and(|file| file.ends_with(".pfb"));
                    if !valid {
                        continue;
                    }
                    let value = (entry.flags, entry.font_file.unwrap().as_bytes().to_vec(), entry.subset);
                    if mode == b'=' {
                        map.insert(key, value);
                    } else {
                        map.entry(key).or_insert(value);
                    }
                }
            }
        }
    };
    // Items not beginning with + - = replace the default map file.
    let replaces_default = entries.iter().any(|(_, text)| !matches!(text.first(), Some(b'+' | b'-' | b'=')));
    if !replaces_default {
        if let Some(text) = read(b"pdftex.map") {
            apply(&String::from_utf8_lossy(&text), b'+', &mut map);
        }
    }
    for (line, text) in entries {
        let (mode, body) = match text.first() {
            Some(&mode @ (b'+' | b'-' | b'=')) => (mode, text[1..].trim_ascii_start()),
            _ => (b'+', text.as_slice()),
        };
        if *line {
            apply(&String::from_utf8_lossy(body), mode, &mut map);
        } else if let Some(text) = read(body) {
            apply(&String::from_utf8_lossy(&text), mode, &mut map);
        }
    }
    map
}

/// lookup_fontmap's subset tag removal: ABCDEF+Name is Name.
pub(crate) fn strip_subset_tag(name: &[u8]) -> &[u8] {
    if name.len() > 7 && name[..6].iter().all(u8::is_ascii_uppercase) && name[6] == b'+' {
        &name[7..]
    } else {
        name
    }
}

/// A font of an included page's resources that pdfTeX writes itself.
#[derive(Clone, Debug)]
pub(crate) struct ReplacedFont {
    /// The font dictionary's object number in the included file.
    pub(crate) object: u32,
    pub(crate) font: Arc<MapFont>,
    pub(crate) stem_v: i32,
    /// GfxFont's encoding, written as the new /Encoding; None when it
    /// is not known here and the original entry is kept.
    pub(crate) encoding: Option<Vec<Option<Arc<[u8]>>>>,
    /// The glyph names of the included font's /CharSet, which pdfTeX
    /// subsets the replacement to (epdf_mark_glyphs); None embeds it
    /// whole (embed_whole_font).
    pub(crate) charset: Option<Vec<Vec<u8>>>,
    /// NTPF 1.3: the numbers the job gave this font's objects.
    pub(crate) numbers: Option<FontNumbers>,
}

/// NTPF 1.3: a replaced font's dictionary and encoding, and its font
/// file's descriptor and /BaseFont name object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FontNumbers {
    pub(crate) dict: usize,
    pub(crate) encoding: usize,
    pub(crate) descriptor: usize,
    pub(crate) name: usize,
}

/// copyFont's test: a Type 1 font with an embedded Type 1 (or Type1C)
/// program whose name the map has.
pub(crate) fn replaced_font(
    file: &PdfFile,
    object: u32,
    lookup: &dyn Fn(&[u8]) -> Option<Arc<MapFont>>,
) -> Option<ReplacedFont> {
    let Ok(Obj::Dict(font)) = file.object(object) else { return None };
    let name = |dict: &Dict, key: &[u8]| match dict.get(key) {
        Some(Obj::Name(name)) => Some(name.clone()),
        _ => None,
    };
    if name(&font, b"Subtype").as_deref() != Some(b"Type1") {
        return None;
    }
    let base_font = name(&font, b"BaseFont")?;
    let Some(Obj::Ref(..)) = font.get(b"FontDescriptor") else { return None };
    let Ok(Obj::Dict(descriptor)) = file.resolve(font.get(b"FontDescriptor")?) else { return None };
    // Each dictionary before it is looked through: many fonts can name one
    // long one, whether the map has them or not.
    file.take_entries(&descriptor).ok()?;
    let program = |key: &[u8]| descriptor.get(key).and_then(|value| file.resolve(value).ok());
    let type1 = match program(b"FontFile") {
        Some(Obj::Stream(dict, raw)) => Some((dict, raw)),
        _ => None,
    };
    let type1c = match program(b"FontFile3") {
        Some(Obj::Stream(dict, _)) => {
            file.take_entries(&dict).ok()?;
            name(&dict, b"Subtype").as_deref() == Some(b"Type1C")
        }
        _ => false,
    };
    if type1.is_none() && !type1c {
        return None;
    }
    let mapped = lookup(&base_font)?;
    // Each keeps its encoding.
    file.work.take(reader::REPLACED_WORK).ok()?;
    let stem_v = match descriptor.get(b"StemV").and_then(|value| file.resolve(value).ok()) {
        Some(Obj::Int(value)) => value as i32,
        Some(Obj::Real(value, _)) => value.round() as i32,
        _ => 0,
    };
    let builtin = type1.and_then(|(dict, raw)| file.builtin(descriptor.get(b"FontFile"), &dict, &raw, builtin_encoding));
    let builtin = builtin.map(|names| names.to_vec());
    let encoding = gfx_encoding(file, &font, builtin);
    let charset = match descriptor.get(b"CharSet").and_then(|value| file.resolve(value).ok()) {
        Some(Obj::Str(text)) if file.take_names(text.iter().filter(|&&byte| byte == b'/').count() + 1).is_ok() => Some(
            text.split(|&byte: &u8| byte == b'/').filter(|name: &&[u8]| !name.is_empty()).map(|name: &[u8]| name.trim_ascii().to_vec()).collect(),
        ),
        _ => None,
    };
    Some(ReplacedFont { object, font: mapped, stem_v, encoding, charset, numbers: None })
}

/// The `dup code /name put` entries of a Type 1 program's clear part.
fn builtin_encoding(program: &[u8]) -> Vec<Option<Arc<[u8]>>> {
    let clear = match program.windows(5).position(|window| window == b"eexec") {
        Some(end) => &program[..end],
        None => program,
    };
    let mut names = vec![None; 256];
    let words = clear
        .split(|byte| byte.is_ascii_whitespace() || matches!(byte, b'[' | b']' | b'{' | b'}'))
        .filter(|word| !word.is_empty());
    // The last four words, not all of them: the program can be long.
    let mut window: [&[u8]; 4] = [b""; 4];
    for word in words {
        window.rotate_left(1);
        window[3] = word;
        if let [b"dup", code, glyph, b"put"] = window {
            if let (Some(code), Some(glyph)) =
                (std::str::from_utf8(code).ok().and_then(|code| code.parse::<u8>().ok()), glyph.strip_prefix(b"/"))
            {
                names[usize::from(code)] = Some(Arc::from(glyph));
            }
        }
    }
    names
}

/// Gfx8BitFont's encoding for a font whose base encoding is the built-in
/// one, with /Differences applied. Named base encodings are not known
/// here.
fn gfx_encoding(file: &PdfFile, font: &Dict, builtin: Option<Vec<Option<Arc<[u8]>>>>) -> Option<Vec<Option<Arc<[u8]>>>> {
    let encoding = match font.get(b"Encoding") {
        None => return builtin,
        Some(value) => file.resolve(value).ok()?,
    };
    let Obj::Dict(dict) = encoding else { return None };
    file.take_entries(&dict).ok()?;
    if dict.get(b"BaseEncoding").is_some() {
        return None;
    }
    let mut names = builtin?;
    if let Some(differences) = dict.get(b"Differences") {
        let Ok(Obj::Array(items)) = file.resolve(differences) else { return None };
        file.take_names(items.len()).ok()?;
        let mut code = 0usize;
        for item in items.iter() {
            match item {
                Obj::Int(value) => code = *value as usize,
                Obj::Name(name) => {
                    if code < 256 {
                        names[code] = Some(name.clone());
                    }
                    code += 1;
                }
                _ => return None,
            }
        }
    }
    Some(names)
}

/// The descriptors pdfTeX writes for replaced fonts, one per map font
/// (fd_tree), and the font dictionaries' new numbers.
#[derive(Default)]
pub(crate) struct EpdfFonts {
    /// The map font, its descriptor and font name objects, and the StemV
    /// of the font that made the descriptor (epdf_create_fontdescriptor).
    descriptors: Vec<(Arc<MapFont>, usize, usize, i32)>,
    /// The glyphs marked in each descriptor's font, None once one use
    /// had no /CharSet; in `descriptors` order.
    glyphs: Vec<Option<std::collections::BTreeSet<Vec<u8>>>>,
    /// NTPF 1.3: each written descriptor's /FontName as written, by its number, for
    /// the document's fonts that share it.
    pub(crate) font_names: std::collections::HashMap<usize, Vec<u8>>,
}

impl EpdfFonts {
    fn descriptor(&mut self, pdf: &mut Pdf, font: &ReplacedFont) -> (usize, usize) {
        let mark = |glyphs: &mut Option<std::collections::BTreeSet<Vec<u8>>>| match (&font.charset, glyphs.as_mut()) {
            (Some(names), Some(glyphs)) => glyphs.extend(names.iter().cloned()),
            // NTPF 1.3: as pdfTeX, a font without /CharSet marks nothing
            // and the program is still subset.
            (None, _) if font.numbers.is_some() => {}
            _ => *glyphs = None,
        };
        // NTPF 1.3: one descriptor per font file, under the job's numbers.
        if let Some(numbers) = font.numbers {
            if let Some(index) = self.descriptors.iter().position(|(_, fd, ..)| *fd == numbers.descriptor) {
                mark(&mut self.glyphs[index]);
                return (numbers.descriptor, self.descriptors[index].2);
            }
            self.descriptors.push((font.font.clone(), numbers.descriptor, numbers.name, font.stem_v));
            let mut glyphs = Some(std::collections::BTreeSet::new());
            mark(&mut glyphs);
            self.glyphs.push(glyphs);
            return (numbers.descriptor, numbers.name);
        }
        if let Some(index) = self.descriptors.iter().position(|(other, ..)| other.ps_name == font.font.ps_name) {
            mark(&mut self.glyphs[index]);
            let (_, fd, name, _) = &self.descriptors[index];
            return (*fd, *name);
        }
        let numbers = (pdf.reserve(), pdf.reserve());
        self.descriptors.push((font.font.clone(), numbers.0, numbers.1, font.stem_v));
        let mut glyphs = Some(std::collections::BTreeSet::new());
        mark(&mut glyphs);
        self.glyphs.push(glyphs);
        numbers
    }

    /// NTPF 1.3: takes a replaced font's descriptor before any page is
    /// written, so that every use, and the document's fonts of the same
    /// file, find it.
    pub(crate) fn register(&mut self, pdf: &mut Pdf, font: &ReplacedFont) {
        self.descriptor(pdf, font);
    }

    /// NTPF 1.3: a document font's glyphs in a descriptor `register`
    /// made; false when there is none under that number.
    pub(crate) fn add_glyphs<'g>(&mut self, descriptor: usize, names: impl Iterator<Item = &'g str>) -> bool {
        let Some(index) = self.descriptors.iter().position(|(_, fd, ..)| *fd == descriptor) else { return false };
        if let Some(glyphs) = self.glyphs[index].as_mut() {
            glyphs.extend(names.map(|name| name.as_bytes().to_vec()));
        }
        true
    }

    /// copyFontDict: the font dictionary without its FontDescriptor,
    /// BaseFont and Encoding, then pdfTeX's own.
    pub(crate) fn font_dict(
        &mut self,
        pdf: &mut Pdf,
        dict: &Dict,
        font: &ReplacedFont,
        out: &mut Vec<u8>,
        write: &mut dyn FnMut(&Obj, &mut Vec<u8>, &mut Pdf),
    ) -> Result<(), PdfError> {
        let (fd, name) = self.descriptor(pdf, font);
        out.extend_from_slice(b"<<\n");
        for (key, value) in &dict.0 {
            let skipped = match key.as_ref() {
                b"FontDescriptor" | b"BaseFont" => true,
                b"Encoding" => font.encoding.is_some(),
                _ => false,
            };
            if skipped {
                continue;
            }
            reader::write_name(key, out);
            out.push(b' ');
            write(value, out, pdf);
            out.push(b'\n');
        }
        out.extend_from_slice(format!("/FontDescriptor {fd} 0 R\n/BaseFont {name} 0 R\n").as_bytes());
        if let Some(names) = &font.encoding {
            // epdf_write_enc.
            let encoding = match font.numbers {
                Some(numbers) if numbers.encoding != 0 => numbers.encoding,
                _ => pdf.reserve(),
            };
            let mut text = b"<<\n/Type /Encoding\n/Differences [".to_vec();
            let mut expected = None;
            for (code, glyph) in names.iter().enumerate() {
                let Some(glyph) = glyph else { continue };
                if glyph.as_ref() == b".notdef" {
                    continue;
                }
                if expected != Some(code) {
                    text.extend_from_slice(format!(" {code}").as_bytes());
                }
                text.push(b' ');
                reader::write_name(glyph, &mut text);
                expected = Some(code + 1);
            }
            text.extend_from_slice(b" ]\n>>");
            pdf.object_bytes(encoding, &text)?;
            out.extend_from_slice(format!("/Encoding {encoding} 0 R\n").as_bytes());
        }
        out.extend_from_slice(b">>");
        Ok(())
    }

    /// write_fontdescriptor for each replaced font: the whole program,
    /// its name object, and metrics from the program's FontBBox, as
    /// writefont.c has them for a font without TFM metrics.
    pub(crate) fn finish(&mut self, pdf: &mut Pdf, objects: &[super::PdfObject]) -> Result<(), PdfError> {
        let mut tags = std::collections::HashSet::new();
        let glyphs = std::mem::take(&mut self.glyphs);
        for ((font, fd, name, stem_v), glyphs) in std::mem::take(&mut self.descriptors).into_iter().zip(glyphs) {
            let (segments, [length1, length2, length3]) =
                super::type1::parse_pfb(&font.program).map_err(|_| super::image::font_error("invalid Type 1 font file", &font, objects))?;
            let clear = String::from_utf8_lossy(segments[0]);
            let words: Vec<&str> = clear
                .split(|c: char| c.is_ascii_whitespace() || matches!(c, '{' | '}' | '[' | ']'))
                .filter(|word| !word.is_empty())
                .collect();
            let after = |key: &str| words.iter().position(|word| *word == key).map(|index| &words[index + 1..]);
            let bbox: Vec<i32> = after("/FontBBox")
                .map(|rest| rest.iter().take(4).filter_map(|word| word.parse::<f64>().ok()).map(|value| value.round() as i32).collect())
                .unwrap_or_default();
            let italic = after("/ItalicAngle")
                .and_then(|rest| rest.first()?.parse::<f64>().ok())
                .map_or(0, |value| value.round() as i32);
            // writet1.c: the glyphs marked, with the codes of the
            // program's own encoding that name them.
            // A damaged program is refused, as for a FONT.
            let lengths = [length1, length2, length3];
            let program = super::subset::Program::parse(&segments, lengths);
            let glyphs = glyphs.filter(|_| font.subset);
            let good = match &program {
                Some(program) => program.is_whole(),
                None => glyphs.is_none() && super::subset::has_its_end(&segments, lengths),
            };
            if !good {
                return Err(super::image::font_error("damaged Type 1 font file", &font, objects));
            }
            let subset = glyphs.zip(program).map(|(glyphs, program)| {
                // The included PDF's /CharSet can have any text: only names
                // that need no escape go out. As in pdfTeX one that the
                // program lacks counts for the tag and is listed.
                let names: Vec<String> = glyphs
                    .into_iter()
                    .filter_map(|name| String::from_utf8(name).ok())
                    .filter(|name| super::type1::valid_glyph_name(name))
                    .collect();
                let shown: std::collections::BTreeSet<&str> =
                    names.iter().map(String::as_str).filter(|name| *name != ".notdef").collect();
                let builtin = builtin_encoding(&font.program);
                let codes: Vec<(u8, &str)> = builtin
                    .iter()
                    .enumerate()
                    .filter_map(|(code, name)| {
                        let name = std::str::from_utf8(name.as_deref()?).ok()?;
                        Some((u8::try_from(code).ok()?, *shown.get(name)?))
                    })
                    .collect();
                program.subset(&shown, &codes, &mut tags, pdf.font_level())
            });
            let file = pdf.reserve();
            let (ps_name_bytes, charset) = match &subset {
                Some(subset) => {
                    let [length1, length2, length3] = subset.lengths;
                    pdf.stream(
                        file,
                        &format!("/Filter /FlateDecode /Length1 {length1} /Length2 {length2} /Length3 {length3} "),
                        &[&subset.packed],
                    )?;
                    (subset.name.as_bytes().to_vec(), format!("/CharSet ({})\n", subset.charset))
                }
                None => {
                    pdf.stream(file, &format!("/Length1 {length1} /Length2 {length2} /Length3 {length3} "), &segments)?;
                    (font.ps_name.clone(), String::new())
                }
            };
            let mut ps_name = Vec::new();
            reader::write_name(&ps_name_bytes, &mut ps_name);
            self.font_names.insert(fd, ps_name[1..].to_vec());
            pdf.object_bytes(name, &ps_name)?;
            let mut text = b"<<\n/Type /FontDescriptor\n/FontName ".to_vec();
            text.extend_from_slice(&ps_name);
            text.extend_from_slice(format!("\n/Flags {}\n", font.flags.unwrap_or(4)).as_bytes());
            if let [x1, y1, x2, y2] = bbox[..] {
                // fix_fontmetrics: Ascent and CapHeight from the top of
                // the box, Descent from its bottom.
                text.extend_from_slice(
                    format!("/FontBBox [{x1} {y1} {x2} {y2}]\n/Ascent {y2}\n/CapHeight {y2}\n/Descent {y1}\n").as_bytes(),
                );
            }
            text.extend_from_slice(format!("/ItalicAngle {italic}\n/StemV {stem_v}\n{charset}/FontFile {file} 0 R\n>>").as_bytes());
            pdf.object_bytes(fd, &text)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_lines() {
        let line = parse_map_line("lmss17 LMSans17-Regular \"enc-tex\" <lm-ec.enc <lmss17.pfb").unwrap();
        assert_eq!((line.ps_name, line.font_file, line.included), (Some("LMSans17-Regular"), Some("lmss17.pfb"), true));
        let slanted = parse_map_line("rptmo Times-Roman \".167 SlantFont\" <8r.enc <utmr8a.pfb").unwrap();
        assert!(slanted.slanted_or_extended);
        assert_eq!(parse_map_line("cmr10 CMR10 4 <<cmr10.pfb").unwrap().flags, Some(4));
        assert!(parse_map_line("% comment").is_none());
        assert_eq!(strip_subset_tag(b"IAKJYQ+LMSans17-Regular"), b"LMSans17-Regular");
        assert_eq!(strip_subset_tag(b"Iakjyq+X"), b"Iakjyq+X");
    }
}
