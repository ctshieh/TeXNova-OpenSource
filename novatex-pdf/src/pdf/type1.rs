// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   pdfTeX, pdftex.web:
//     Copyright 1996-2026 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, writet1.c:
//     Copyright 1996-2023 Han The Thanh <thanh@pdftex.org>
//   pdfTeX, writefont.c:
//     Copyright 1996-2021 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, tounicode.c:
//     Copyright 2006-2023 Han The Thanh, <thanh@pdftex.org>
// Changed by TeXNova between 2026-12-16 and 2026-12-25.
//! Original Type 1 font programs and their AFM character names.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::font::Font;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FontResourceError {
    InvalidPfb,
    InvalidAfm,
    MismatchedFontName,
    InvalidUnicodeMap,
}

/// A matched TFM, PFB and AFM resource. Glyph widths for PDF come from the
/// TFM used by the layout engine. The PFB supplies the actual outlines.
pub struct Type1Font<'a> {
    pub(crate) font: &'a Font,
    pub(crate) name: &'a str,
    pub(crate) bbox: [f64; 4],
    pub(crate) ascent: f64,
    pub(crate) descent: f64,
    pub(crate) cap_height: f64,
    pub(crate) x_height: Option<f64>,
    pub(crate) italic_angle: f64,
    pub(crate) stem_v: f64,
    pub(crate) flags: u32,
    /// NTPF 1.3: false for a font the PDF names without its program.
    pub(crate) embedded: bool,
    /// NTPF 1.3: \pdfnobuiltintounicode for a font without a program.
    pub(crate) no_tounicode: bool,
    pub(crate) names: [Option<&'a str>; 256],
    pub(crate) segments: Vec<&'a [u8]>,
    pub(crate) lengths: [usize; 3],
    /// Whether the PDF embeds the glyphs used only (a map line's `<`),
    /// not the whole program (`<<`).
    pub(crate) subset: bool,
    /// What the program gives every font drawn with it, kept by a caller
    /// that sends the program again (Type1Font::from_font_file_with).
    pub(crate) shared: std::sync::Arc<Type1Program>,
    /// The TFM's name, for \pdfglyphtounicode{tfm:<name>/<glyph>}.
    pub(crate) tfm: Option<&'a str>,
    /// The whole font program, for the XeTeX backend's Type 1 to CFF
    /// conversion.
    pub(crate) pfb: &'a [u8],
    /// `names` come from the map line's encoding file.
    pub(crate) map_encoding: bool,
    /// That file's vector name (`/Name [`), for xdvipdfmx's ToUnicode.
    pub(crate) encoding_name: Option<&'a str>,
    /// NTPF 1.6: drawn from bitmaps; the fields of a program are empty.
    pub(crate) bitmap: Option<std::sync::Arc<super::bitmap::BitmapFont>>,
}

/// What a Type 1 program (with its encoding file) gives every font drawn
/// with it, whatever the TFM: the clear text's and private dictionary's
/// values, the parsed program for subsetting, the program compressed whole,
/// and the last subset written. A caller that sends the same program again
/// keeps it (`Type1Font::shared_program`) and hands it back.
#[derive(Default)]
pub struct Type1Program {
    parsed: Option<ParsedProgram>,
    /// With the compress level.
    pub(crate) packed: std::sync::Mutex<Option<(u8, std::sync::Arc<[u8]>)>>,
    pub(crate) program: std::sync::OnceLock<Option<super::subset::Program>>,
    cut_short: std::sync::OnceLock<bool>,
    /// The last subset written: a later PDF of the same glyphs reuses it.
    last_subset: std::sync::Mutex<Option<LastSubset>>,
}

/// A subset and what it was made from.
struct LastSubset {
    names: Vec<String>,
    /// The codes that show them, which its /Encoding lists.
    codes: Vec<(u8, String)>,
    subset: std::sync::Arc<super::subset::Subset>,
}

/// Where a glyph name is: at a range of the clear text or of the encoding
/// file, or StandardEncoding's for the code.
#[derive(Clone, Copy)]
enum NamePlace {
    Clear(u32, u32),
    Encoding(u32, u32),
    Standard,
}

/// from_font_file's reading of the program, as byte ranges of the clear
/// text (or, for a glyph name from the encoding file, of that file).
struct ParsedProgram {
    name: (u32, u32),
    bbox: [f64; 4],
    italic_angle: f64,
    /// The program's own /Ascender, /CapHeight, /Descender and /XHeight.
    heights: [Option<f64>; 4],
    stem_v: Option<f64>,
    names: [Option<NamePlace>; 256],
    encoding_name: Option<(u32, u32)>,
}

impl<'a> Type1Font<'a> {
    /// The same resource for other metrics: an expanded font (NTPF 1.3),
    /// which shows its base font's glyphs and never makes a dictionary.
    pub(crate) fn derived(&self, font: &'a Font) -> Self {
        Self {
            font,
            name: self.name,
            bbox: self.bbox,
            ascent: self.ascent,
            descent: self.descent,
            cap_height: self.cap_height,
            x_height: self.x_height,
            italic_angle: self.italic_angle,
            stem_v: self.stem_v,
            flags: self.flags,
            embedded: self.embedded,
            no_tounicode: self.no_tounicode,
            names: self.names,
            segments: self.segments.clone(),
            lengths: self.lengths,
            subset: self.subset,
            shared: self.shared.clone(),
            tfm: self.tfm,
            pfb: self.pfb,
            map_encoding: self.map_encoding,
            encoding_name: self.encoding_name,
            bitmap: self.bitmap.clone(),
        }
    }

    /// What this font's program gives every font drawn with it, for
    /// `from_font_file_with`.
    pub fn shared_program(&self) -> std::sync::Arc<Type1Program> {
        self.shared.clone()
    }

    /// The font embedded whole, as a map line's `<<` asks.
    pub fn embed_whole(mut self) -> Self {
        self.subset = false;
        self
    }

    /// An error for a program that would not show in viewers, with nobody
    /// told: damaged, or in a writing not known here and not embedded whole. In XeTeX
    /// mode the program is read again later, with errors of its own.
    pub(crate) fn checked(self, xetex: bool) -> Result<Self, FontResourceError> {
        let good = if xetex {
            let private = || decrypt_eexec(self.segments.get(1).copied().unwrap_or_default());
            !self.shared.cut_short.get_or_init(|| super::subset::is_cut_short(&private()))
        } else {
            match self.program() {
                Some(program) => program.is_whole(),
                None => !self.subset && super::subset::has_its_end(&self.segments, self.lengths),
            }
        };
        if good { Ok(self) } else { Err(FontResourceError::InvalidPfb) }
    }

    /// The subset of the glyphs `shown`, from the last one when it has
    /// the same glyphs and its tag is still free in this PDF (`taken`).
    /// None when the program cannot be parsed for subsetting.
    pub(crate) fn subset_for(
        &self,
        shown: &std::collections::BTreeSet<&str>,
        codes: &[(u8, &str)],
        taken: &mut std::collections::HashSet<String>,
        level: u8,
    ) -> Option<std::sync::Arc<super::subset::Subset>> {
        if !self.subset {
            return None;
        }
        let program = self.program()?;
        let mut last = self.shared.last_subset.lock().unwrap();
        if let Some(LastSubset { names, codes: kept, subset }) = last.as_ref() {
            let tag = subset.name.split('+').next().unwrap_or("");
            // Only when a new subset would get the same tag: the output
            // must not depend on what was written before.
            let same_codes = kept.len() == codes.len() && kept.iter().zip(codes).all(|(a, b)| a.0 == b.0 && a.1 == b.1);
            if subset.level == level && same_codes && names.len() == shown.len() && names.iter().zip(shown).all(|(a, b)| a == b) && program.next_tag(shown, taken) == tag {
                taken.insert(tag.to_owned());
                return Some(subset.clone());
            }
        }
        let subset = std::sync::Arc::new(program.subset(shown, codes, taken, level));
        *last = Some(LastSubset {
            names: shown.iter().map(|name| (*name).to_owned()).collect(),
            codes: codes.iter().map(|&(code, name)| (code, name.to_owned())).collect(),
            subset: subset.clone(),
        });
        Some(subset)
    }

    /// The whole program, compressed at `level` as pack_font takes it.
    pub(crate) fn whole_packed(&self, level: u8) -> std::sync::Arc<[u8]> {
        let mut last = self.shared.packed.lock().unwrap();
        match last.as_ref() {
            Some((kept, packed)) if *kept == level => packed.clone(),
            _ => {
                let packed: std::sync::Arc<[u8]> = super::pack_font(&self.segments.concat(), level).into();
                *last = Some((level, packed.clone()));
                packed
            }
        }
    }

    /// The parsed program; None for one that is embedded whole as it is
    /// because its glyphs are not found.
    pub(crate) fn program(&self) -> Option<&super::subset::Program> {
        self.shared.program.get_or_init(|| super::subset::Program::parse(&self.segments, self.lengths)).as_ref()
    }

    /// Names the font's TFM: pdfTeX's ToUnicode looks up
    /// `tfm:<name>/<glyph>` before the glyph name alone (glyphtounicode.tex
    /// maps lmmi12's phi1 to U+03C6 that way, against phi1's U+03D5).
    pub fn with_tfm_name(mut self, name: &'a str) -> Self {
        self.tfm = Some(name);
        self
    }

    pub fn new(font: &'a Font, pfb: &'a [u8], afm: &'a str) -> Result<Self, FontResourceError> {
        let (segments, lengths) = parse_pfb(pfb)?;
        let ps_name = words(segments[0], b"")
            .skip_while(|&part| part != "/FontName")
            .nth(1)
            .and_then(|part| part.strip_prefix('/'))
            .filter(|name| valid_name(name))
            .ok_or(FontResourceError::InvalidPfb)?;
        let mut name = None;
        let mut bbox = None;
        let mut ascent = None;
        let mut descent = None;
        let mut cap_height = None;
        let mut x_height = None;
        let mut italic_angle = 0.0;
        let mut stem_v = 80.0;
        let mut fixed = false;
        let mut in_metrics = false;
        let mut names = [None; 256];
        for line in afm.lines() {
            let mut fields = line.split_ascii_whitespace();
            match fields.next() {
                Some("FontName") => name = fields.next().filter(|part| valid_name(part)),
                Some("FontBBox") => {
                    let coords = [
                        afm_number(fields.next())?,
                        afm_number(fields.next())?,
                        afm_number(fields.next())?,
                        afm_number(fields.next())?,
                    ];
                    if coords[0] > coords[2] || coords[1] > coords[3] {
                        return Err(FontResourceError::InvalidAfm);
                    }
                    bbox = Some(coords);
                }
                Some("Ascender") => ascent = Some(afm_number(fields.next())?),
                Some("Descender") => descent = Some(afm_number(fields.next())?),
                Some("CapHeight") => cap_height = Some(afm_number(fields.next())?),
                Some("XHeight") => x_height = Some(afm_number(fields.next())?),
                Some("ItalicAngle") => italic_angle = afm_number(fields.next())?,
                Some("StdVW") => stem_v = afm_number(fields.next())?,
                Some("IsFixedPitch") => fixed = fields.next() == Some("true"),
                Some("StartCharMetrics") => in_metrics = true,
                Some("EndCharMetrics") => in_metrics = false,
                Some("C" | "CH") if in_metrics => parse_character(line, &mut names)?,
                _ => {}
            }
        }
        let name = name.ok_or(FontResourceError::InvalidAfm)?;
        if name != ps_name {
            return Err(FontResourceError::MismatchedFontName);
        }
        let bbox = bbox.ok_or(FontResourceError::InvalidAfm)?;
        let ascent = ascent.unwrap_or(bbox[3]);
        let descent = descent.unwrap_or(bbox[1]);
        let cap_height = cap_height.unwrap_or(ascent);
        // The explicit PDF Encoding retains TeX-specific glyph slots.
        let flags = 4 | u32::from(fixed) | if italic_angle != 0.0 { 64 } else { 0 };
        Ok(Self {
            font,
            name,
            bbox,
            ascent,
            descent,
            cap_height,
            x_height,
            italic_angle,
            stem_v,
            flags,
            embedded: true,
            no_tounicode: false,
            names,
            segments,
            lengths,
            subset: true,
            shared: std::sync::Arc::default(),
            tfm: None,
            pfb,
            map_encoding: false,
            encoding_name: None,
            bitmap: None,
        })
    }
}

/// The words of a program's clear text, between white space and these
/// delimiters. A notice can have bytes that are no UTF-8 (the copyright sign of
/// Windows or the Mac); a word with one is no key or number, nor a name that
/// `valid_name` takes: "/\0".
fn words<'t>(clear: &'t [u8], delimiters: &'static [u8]) -> impl Iterator<Item = &'t str> {
    clear
        .split(|byte| byte.is_ascii_whitespace() || delimiters.contains(byte))
        .filter(|word| !word.is_empty())
        .map(|word| std::str::from_utf8(word).unwrap_or("/\0"))
}

impl<'a> Type1Font<'a> {
    /// A font as pdfTeX writes it from a map entry, without an AFM
    /// (writefont.c and writet1.c): the descriptor's FontBBox and
    /// ItalicAngle come from the font program's clear text and StemV from
    /// /StdVW in its private dictionary; Ascent, CapHeight and Descent are
    /// the TFM's height of `h` and `H` and depth of `y`, XHeight its
    /// x-height, where the clear text has no /Ascender and so on. Glyph
    /// names come from the map line's encoding file when it has one (`ReEncodeFont`), otherwise from the font's own /Encoding.
    pub fn from_font_file(font: &'a Font, pfb: &'a [u8], encoding: Option<&'a str>) -> Result<Self, FontResourceError> {
        Self::from_font_file_with(font, pfb, encoding, None)
    }

    /// `from_font_file` with what an earlier call for the same `pfb` and
    /// `encoding` bytes parsed (`shared_program`), so the program is read,
    /// decrypted and subset once per process rather than once per PDF.
    pub fn from_font_file_with(
        font: &'a Font,
        pfb: &'a [u8],
        encoding: Option<&'a str>,
        known: Option<&std::sync::Arc<Type1Program>>,
    ) -> Result<Self, FontResourceError> {
        let (segments, lengths) = parse_pfb(pfb)?;
        let clear = segments[0];
        let shared = match known.filter(|known| known.parsed.is_some()) {
            Some(known) => known.clone(),
            None => std::sync::Arc::new(Type1Program { parsed: Some(Self::parse_clear(clear, &segments, encoding)?), ..Type1Program::default() }),
        };
        let held = shared.clone();
        let parsed = held.parsed.as_ref().unwrap();
        // A name that was found there.
        let in_clear = |(start, end): (u32, u32)| std::str::from_utf8(&clear[start as usize..end as usize]).unwrap_or("");
        let mut names = [None; 256];
        for (code, (slot, place)) in names.iter_mut().zip(&parsed.names).enumerate() {
            *slot = place.and_then(|place| match place {
                NamePlace::Clear(start, end) => Some(in_clear((start, end))),
                NamePlace::Encoding(start, end) => encoding.map(|text| &text[start as usize..end as usize]),
                NamePlace::Standard => super::subset::standard_encoding(code as u8),
            });
        }
        let name = in_clear(parsed.name);
        let (bbox, italic_angle) = (parsed.bbox, parsed.italic_angle);
        // divide_scaled(x, pdf_font_size, 3): thousandths of the size as
        // pdf_use_font stores it, rounded to 6 decimals of a bp and back
        // to sp (655358 for 10pt), which moves values just under a half.
        let size = super::font_size(font).1.max(1);
        let thousandths = |value: i32| super::divide_scaled(i64::from(value), size, 3).0 as f64;
        let height = |code: u8| font.glyph(code).map_or(0, |metrics| metrics.height);
        let depth = |code: u8| font.glyph(code).map_or(0, |metrics| metrics.depth);
        // Without /StdVW a third of the period's width.
        let stem_v = parsed.stem_v.unwrap_or_else(|| thousandths(font.glyph(b'.').map_or(0, |metrics| metrics.width) / 3));
        let [ascender, cap_height, descender, x_height] = parsed.heights;
        Ok(Self {
            font,
            name,
            bbox,
            ascent: ascender.unwrap_or_else(|| thousandths(height(b'h'))),
            descent: descender.unwrap_or_else(|| -thousandths(depth(b'y'))),
            cap_height: cap_height.unwrap_or_else(|| thousandths(height(b'H'))),
            x_height: Some(x_height.unwrap_or_else(|| thousandths(font.parameter(5).unwrap_or(0)))),
            italic_angle,
            stem_v,
            flags: 4,
            embedded: true,
            no_tounicode: false,
            names,
            segments,
            lengths,
            subset: true,
            shared,
            tfm: None,
            pfb,
            map_encoding: encoding.is_some(),
            encoding_name: parsed.encoding_name.zip(encoding).map(|((start, end), text)| &text[start as usize..end as usize]),
            bitmap: None,
        })
    }

    /// What `from_font_file` reads from the program's clear text, its
    /// private dictionary and the encoding file, as offsets into them.
    fn parse_clear(clear: &[u8], segments: &[&[u8]], encoding: Option<&str>) -> Result<ParsedProgram, FontResourceError> {
        let words: Vec<&str> = words(clear, b"{}[]").collect();
        // Every clear part ends so; one that does not was cut short, and
        // may lack part of its /Encoding.
        if !words.contains(&"eexec") {
            return Err(FontResourceError::InvalidPfb);
        }
        let after = |key: &str| words.iter().position(|word| *word == key).map(|index| &words[index + 1..]);
        let name = after("/FontName")
            .and_then(|rest| rest.first())
            .and_then(|word| word.strip_prefix('/'))
            .filter(|name| valid_name(name))
            .ok_or(FontResourceError::InvalidPfb)?;
        let number = |word: &str| word.parse::<f64>().ok().filter(|value| value.is_finite());
        // writet1.c keeps these numbers as integers (and 0 without a sign).
        let whole = |value: f64| value.trunc() + 0.0;
        let bbox = after("/FontBBox")
            .and_then(|rest| {
                let values: Vec<f64> = rest.iter().take(4).filter_map(|word| number(word)).map(whole).collect();
                <[f64; 4]>::try_from(values).ok()
            })
            .ok_or(FontResourceError::InvalidPfb)?;
        let italic_angle = after("/ItalicAngle").and_then(|rest| number(rest.first()?)).map_or(0.0, whole);
        // font_keys: numbers of the program come before the TFM's.
        let heights = ["/Ascender", "/CapHeight", "/Descender", "/XHeight"].map(|key| after(key).and_then(|rest| number(rest.first()?)).map(whole));
        let mut names: [Option<&str>; 256] = [None; 256];
        let standard = encoding.is_none() && words.windows(3).any(|window| matches!(window, ["/Encoding", "StandardEncoding", "def"]));
        match encoding {
            Some(text) => encoding_vector(text, &mut names)?,
            // The font's own encoding by its name: `places` has the names.
            None if standard => {}
            None => {
                // dup <code> /<name> put, where a name also ends the
                // number before it ("dup 0/uni7D00 put", FontForge).
                let tokens: Vec<&str> = words
                    .iter()
                    .flat_map(|word| match word.find('/') {
                        Some(slash) if slash > 0 => vec![&word[..slash], &word[slash..]],
                        _ => vec![*word],
                    })
                    .collect();
                for at in 0..tokens.len() {
                    // Parts copied inside the array, which PostScript and
                    // t1_builtin_enc do in this order (cmcyr7.pfb):
                    // dup dup <from> <count> getinterval <to> exch putinterval
                    // dup dup <to> exch <from> get put
                    // Each is done once, where it stands: a copy of a copy
                    // takes what is there by then.
                    let copied = match tokens[at..] {
                        ["dup", "dup", from, count, "getinterval", to, "exch", "putinterval", ..] => Some((from, count, to)),
                        ["dup", "dup", to, "exch", from, "get", "put", ..] => Some((from, "1", to)),
                        _ => None,
                    };
                    if let Some((from, count, to)) = copied {
                        let number = |word: &str| word.parse::<usize>().ok().filter(|&number| number <= 256);
                        if let (Some(from), Some(count), Some(to)) = (number(from), number(count), number(to)) {
                            // Not a part that leaves the array.
                            if from + count <= 256 && to + count <= 256 {
                                names.copy_within(from..from + count, to);
                            }
                        }
                    }
                    if let ["dup", code, glyph, "put", ..] = tokens[at..] {
                        if let (Ok(code), Some(glyph)) = (code.parse::<u8>(), glyph.strip_prefix('/')) {
                            if !valid_glyph_name(glyph) {
                                return Err(FontResourceError::InvalidPfb);
                            }
                            names[usize::from(code)] = Some(glyph);
                        }
                    }
                }
            }
        }
        let private = decrypt_eexec(segments.get(1).copied().unwrap_or_default());
        let stem_v = std_vw(&private);
        let offset = |part: &str, base: &[u8]| {
            let start = part.as_ptr() as usize - base.as_ptr() as usize;
            (start as u32, (start + part.len()) as u32)
        };
        let within = |part: &str, base: &[u8]| {
            let at = part.as_ptr() as usize;
            at >= base.as_ptr() as usize && at + part.len() <= base.as_ptr() as usize + base.len()
        };
        let mut places = [None; 256];
        for (place, name) in places.iter_mut().zip(names) {
            *place = name.map(|name| match encoding {
                Some(text) if within(name, text.as_bytes()) => {
                    let (start, end) = offset(name, text.as_bytes());
                    NamePlace::Encoding(start, end)
                }
                _ => {
                    let (start, end) = offset(name, clear);
                    NamePlace::Clear(start, end)
                }
            });
        }
        if standard {
            places = std::array::from_fn(|code| super::subset::standard_encoding(code as u8).map(|_| NamePlace::Standard));
        }
        let encoding_name = encoding.and_then(|text| {
            let before = &text[..text.find('[')?];
            let name = before.lines().filter(|line| !line.trim_start().starts_with('%')).flat_map(str::split_whitespace).filter_map(|token| token.strip_prefix('/')).last()?;
            Some(offset(name, text.as_bytes()))
        });
        Ok(ParsedProgram { name: offset(name, clear), bbox, italic_angle, heights, stem_v, names: places, encoding_name })
    }
}

impl<'a> Type1Font<'a> {
    /// NTPF 1.6 BITMAP_FONT. `name` tells the dictionaries apart: one for
    /// all fonts of a name, which draw the same.
    pub(crate) fn from_bitmaps(font: &'a Font, name: &'a str, bitmap: std::sync::Arc<super::bitmap::BitmapFont>) -> Self {
        Self {
            font,
            name,
            bbox: [0.0; 4],
            ascent: 0.0,
            descent: 0.0,
            cap_height: 0.0,
            x_height: None,
            italic_angle: 0.0,
            stem_v: 0.0,
            flags: 4,
            embedded: true,
            no_tounicode: true,
            names: [None; 256],
            segments: Vec::new(),
            lengths: [0; 3],
            subset: false,
            shared: std::sync::Arc::default(),
            tfm: None,
            pfb: &[],
            map_encoding: false,
            encoding_name: None,
            bitmap: Some(bitmap),
        }
    }

    /// NTPF 1.3: a Type 1 font the PDF names without embedding a program
    /// (a map line without a font file, as for the standard 14 fonts).
    /// The descriptor's metrics come from the TFM: Ascent, CapHeight and
    /// Descent from `h`, `H` and `y`, XHeight the x-height, StemV a third
    /// of the width of `.`, FontBBox [0 Descent quad max(Ascent,
    /// CapHeight)], ItalicAngle 0; Flags the map line's, else the standard
    /// font's, else 34. Glyph names come from the encoding file only.
    pub(crate) fn named(
        font: &'a Font,
        ps_name: &'a str,
        flags: Option<i32>,
        encoding: Option<&'a str>,
        no_tounicode: bool,
    ) -> Result<Self, FontResourceError> {
        if !valid_name(ps_name) {
            return Err(FontResourceError::InvalidPfb);
        }
        let mut names = [None; 256];
        if let Some(text) = encoding {
            encoding_vector(text, &mut names)?;
        }
        let size = super::font_size(font).1.max(1);
        let thousandths = |value: i32| super::divide_scaled(i64::from(value), size, 3).0 as f64;
        let height = |code: u8| font.glyph(code).map_or(0, |metrics| metrics.height);
        let depth = |code: u8| font.glyph(code).map_or(0, |metrics| metrics.depth);
        let width = |code: u8| font.glyph(code).map_or(0, |metrics| metrics.width);
        let ascent = thousandths(height(b'h'));
        let cap_height = thousandths(height(b'H'));
        let descent = (-thousandths(depth(b'y'))).min(0.0);
        let quad = thousandths(font.parameter(6).unwrap_or(0));
        let flags = match flags {
            Some(flags) => flags as u32,
            None => standard_flags(ps_name).unwrap_or(34),
        };
        Ok(Self {
            font,
            name: ps_name,
            bbox: [0.0, descent, quad, ascent.max(cap_height)],
            ascent,
            descent,
            cap_height,
            x_height: Some(thousandths(font.parameter(5).unwrap_or(0))),
            italic_angle: 0.0,
            stem_v: thousandths(width(b'.') / 3),
            flags,
            embedded: false,
            no_tounicode,
            names,
            segments: Vec::new(),
            lengths: [0; 3],
            subset: false,
            shared: std::sync::Arc::default(),
            tfm: None,
            pfb: &[],
            map_encoding: encoding.is_some(),
            encoding_name: None,
            bitmap: None,
        })
    }
}

/// The /Flags pdfTeX gives a standard 14 font named without its program
/// and without flags in its map line.
fn standard_flags(ps_name: &str) -> Option<u32> {
    const FORCE_BOLD: u32 = 1 << 18;
    Some(match ps_name {
        "Courier" => 35,
        "Courier-Bold" => 35 | FORCE_BOLD,
        "Courier-Oblique" => 99,
        "Courier-BoldOblique" => 99 | FORCE_BOLD,
        "Helvetica" => 32,
        "Helvetica-Bold" => 32 | FORCE_BOLD,
        "Helvetica-Oblique" => 96,
        "Helvetica-BoldOblique" => 96 | FORCE_BOLD,
        "Times-Roman" => 34,
        "Times-Bold" => 34 | FORCE_BOLD,
        "Times-Italic" => 98,
        "Times-BoldItalic" => 98 | FORCE_BOLD,
        "Symbol" | "ZapfDingbats" => 4,
        _ => return None,
    })
}

/// The names of a PostScript encoding vector, `/Name [ /a /b … ] def`. One
/// of fewer than 256 names gives .notdef for the other codes, as in pdfTeX.
fn encoding_vector<'a>(text: &'a str, names: &mut [Option<&'a str>; 256]) -> Result<(), FontResourceError> {
    let body = text
        .lines()
        .map(|line| line.split('%').next().unwrap_or(""))
        .collect::<Vec<_>>();
    let mut code = 0_usize;
    let mut open = false;
    for line in body {
        for word in line.split_ascii_whitespace() {
            let mut word = word;
            if !open {
                let Some(index) = word.find('[') else { continue };
                open = true;
                word = &word[index + 1..];
            }
            if word.starts_with(']') {
                return Ok(());
            }
            for glyph in word.split('/').filter(|part| !part.is_empty()) {
                let glyph = glyph.trim_end_matches(']');
                if code >= 256 {
                    return Err(FontResourceError::InvalidPfb);
                }
                if !valid_glyph_name(glyph) {
                    return Err(FontResourceError::InvalidPfb);
                }
                if glyph != ".notdef" {
                    names[code] = Some(glyph);
                }
                code += 1;
            }
            if word.ends_with(']') {
                return Ok(());
            }
        }
    }
    Err(FontResourceError::InvalidPfb)
}

/// eexec decryption (Type 1 spec §7.2), the 4 lead bytes dropped.
fn decrypt_eexec(data: &[u8]) -> Vec<u8> {
    let mut r: u16 = 55665;
    let mut plain = Vec::with_capacity(data.len());
    for &cipher in data {
        plain.push(cipher ^ (r >> 8) as u8);
        r = (u16::from(cipher).wrapping_add(r)).wrapping_mul(52845).wrapping_add(22719);
    }
    plain.drain(..plain.len().min(4));
    plain
}

fn std_vw(private: &[u8]) -> Option<f64> {
    let line = private.split(|byte| matches!(byte, b'\n' | b'\r')).filter_map(|line| line.trim_ascii_start().strip_prefix(b"/StdVW")).last()?;
    let number = line.split(|byte| byte.is_ascii_whitespace() || b"[]{}".contains(byte)).find(|word| !word.is_empty())?;
    let value: f64 = std::str::from_utf8(number).ok()?.parse().ok()?;
    (value.is_finite() && value.abs() <= 1e6).then(|| value.trunc() + 0.0)
}

/// The program as a .pfb file with one part each of clear text, encrypted
/// bytes and trailer, as `parse_pfb`'s callers need it: a .pfa file has no
/// parts, and some .pfb files split theirs, have bytes after the end or lack
/// its mark. What is neither is left alone, for `parse_pfb` to refuse.
pub(crate) fn regular_program(data: std::sync::Arc<[u8]>) -> std::sync::Arc<[u8]> {
    match irregular_parts(&data) {
        Some(parts) => {
            let mut out = Vec::with_capacity(parts.iter().map(Vec::len).sum::<usize>() + 20);
            for (kind, part) in [1, 2, 1].into_iter().zip(&parts) {
                if kind == 1 && part.is_empty() {
                    continue;
                }
                out.extend_from_slice(&[0x80, kind]);
                out.extend_from_slice(&(part.len() as u32).to_le_bytes());
                out.extend_from_slice(part);
            }
            out.extend_from_slice(&[0x80, 3]);
            out.into()
        }
        None => data,
    }
}

/// The three parts of a program that has to be written anew.
fn irregular_parts(data: &[u8]) -> Option<[Vec<u8>; 3]> {
    if data.first() == Some(&0x80) {
        let end = pfb_end(data)?;
        let ended;
        let parts = if data[..end].ends_with(&[0x80, 3]) {
            &data[..end]
        } else {
            ended = [&data[..end], &[0x80, 3]].concat();
            &ended[..]
        };
        let (segments, lengths) = parse_pfb(parts).ok()?;
        if parts.len() == data.len() && segments.len() <= 3 && segments[0].len() == lengths[0] && segments[1].len() == lengths[1] {
            return None;
        }
        let mut all = segments.concat();
        let trailer = all.split_off(lengths[0] + lengths[1]);
        let private = all.split_off(lengths[0]);
        return Some([all, private, trailer]);
    }
    if !data.starts_with(b"%!") {
        return None;
    }
    // Type 1 Font Format, chapter 7.2: hexadecimal digits after `eexec`,
    // then 512 zeros and cleartomark.
    let find = |needle: &[u8]| data.windows(needle.len()).position(|window| window == needle);
    let start = find(b"currentfile eexec")? + 17;
    let start = start + data[start..].iter().take_while(|byte| byte.is_ascii_whitespace()).count();
    let trailer = data.windows(11).rposition(|window| window == b"cleartomark").filter(|&at| at > start);
    let mut end = trailer.unwrap_or(data.len());
    let mut zeros = 0;
    while trailer.is_some() && end > start && zeros < 512 {
        match data[end - 1] {
            b'0' => zeros += 1,
            byte if byte.is_ascii_whitespace() => {}
            _ => break,
        }
        end -= 1;
    }
    let digits: Vec<u8> = data[start..end].iter().filter(|byte| !byte.is_ascii_whitespace()).map_while(|&byte| char::from(byte).to_digit(16)).map(|digit| digit as u8).collect();
    let private = digits.chunks_exact(2).map(|pair| pair[0] << 4 | pair[1]).collect();
    Some([data[..start].to_vec(), private, data[end..].to_vec()])
}

/// Where a .pfb file's parts end, with the mark of the end if there is one.
fn pfb_end(data: &[u8]) -> Option<usize> {
    let mut at = 0_usize;
    loop {
        if at == data.len() {
            return Some(at);
        }
        match data.get(at..at.checked_add(2)?)? {
            [0x80, 3] => return Some(at + 2),
            [0x80, _] => {
                let size = data.get(at + 2..at + 6)?;
                at = at.checked_add(6)?.checked_add(u32::from_le_bytes(size.try_into().ok()?) as usize)?;
            }
            _ => return None,
        }
    }
}

pub(super) fn parse_pfb(data: &[u8]) -> Result<(Vec<&[u8]>, [usize; 3]), FontResourceError> {
    let mut position = 0;
    let mut stage = 0;
    let mut segments = Vec::new();
    let mut lengths = [0usize; 3];
    loop {
        let header = data
            .get(position..position + 2)
            .ok_or(FontResourceError::InvalidPfb)?;
        let [0x80, kind] = header else {
            return Err(FontResourceError::InvalidPfb);
        };
        position += 2;
        match (*kind, stage) {
            (1, 0 | 2) => {}
            (2, 0 | 1) => stage = 1,
            (1, 1) => stage = 2,
            (3, 1 | 2) if position == data.len() && lengths[0] != 0 && lengths[1] != 0 => {
                return Ok((segments, lengths))
            }
            _ => return Err(FontResourceError::InvalidPfb),
        }
        let size = data
            .get(position..position + 4)
            .ok_or(FontResourceError::InvalidPfb)?;
        let size = u32::from_le_bytes(size.try_into().unwrap()) as usize;
        position += 4;
        let end = position
            .checked_add(size)
            .ok_or(FontResourceError::InvalidPfb)?;
        segments.push(
            data.get(position..end)
                .ok_or(FontResourceError::InvalidPfb)?,
        );
        lengths[stage] += size;
        position = end;
    }
}

fn afm_number(field: Option<&str>) -> Result<f64, FontResourceError> {
    field
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|number| number.is_finite() && number.abs() <= 1_000_000.0)
        .ok_or(FontResourceError::InvalidAfm)
}

fn parse_character<'a>(
    line: &'a str,
    names: &mut [Option<&'a str>; 256],
) -> Result<(), FontResourceError> {
    let mut code = None;
    let mut name = None;
    for field in line.split(';') {
        let mut words = field.split_ascii_whitespace();
        match words.next() {
            Some("C") => code = words.next().and_then(|value| value.parse::<u8>().ok()),
            Some("CH") => {
                code = words
                    .next()
                    .and_then(|value| value.strip_prefix('<')?.strip_suffix('>'))
                    .and_then(|value| u8::from_str_radix(value, 16).ok());
            }
            Some("N") => name = words.next().filter(|name| valid_name(name)),
            _ => {}
        }
    }
    if let Some(code) = code {
        let name = name.ok_or(FontResourceError::InvalidAfm)?;
        let slot = &mut names[usize::from(code)];
        if slot.is_some_and(|existing| existing != name) {
            return Err(FontResourceError::InvalidAfm);
        }
        *slot = Some(name);
    }
    Ok(())
}

/// A name that is the same in PostScript and in PDF, without an escape. (The
/// musical font feta20 has a glyph `pedal.*`.)
fn valid_name(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic() && !b"()<>[]{}/%#\\".contains(&byte))
}

/// A glyph's name can have letters beyond ASCII, too, which pdfTeX writes as
/// they are: Gudea-Italic has a glyph `C\u{92}rculo0`.
pub(super) fn valid_glyph_name(value: &str) -> bool {
    !value.is_empty() && value.split(|c: char| !c.is_ascii()).all(|part| part.is_empty() || valid_name(part))
}

/// Unicode glyph-name mappings supplied by the host, normally TeX Live's
/// glyphtounicode.tex. Values are encoded as UTF-16BE in the PDF CMap.
#[derive(Default)]
pub struct GlyphUnicode<'a> {
    mappings: HashMap<&'a str, String>,
    /// Whether ToUnicode is generated at all (\pdfgentounicode), so that
    /// names outside the table are read as uniXXXX and uXXXX names.
    enabled: bool,
}

impl<'a> GlyphUnicode<'a> {
    pub fn from_tex(text: &'a str) -> Result<Self, FontResourceError> {
        let mut mappings = HashMap::new();
        for line in text.lines() {
            let Some(line) = line.trim_start().strip_prefix("\\pdfglyphtounicode{") else {
                continue;
            };
            let (name, value) = line
                .split_once("}{")
                .ok_or(FontResourceError::InvalidUnicodeMap)?;
            let (value, _) = value
                .split_once('}')
                .ok_or(FontResourceError::InvalidUnicodeMap)?;
            if let Some(hex) = unicode_hex(value)? {
                mappings.insert(name, hex);
            }
        }
        Ok(Self { mappings, enabled: true })
    }

    /// The pairs \pdfglyphtounicode stored (pdftex.web glyph_to_unicode),
    /// later ones replacing earlier ones; values that are not hexadecimal
    /// code points are left out.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mappings = pairs
            .into_iter()
            .filter_map(|(name, value)| Some((name, unicode_hex(value).ok()??)))
            .collect();
        Self { mappings, enabled: true }
    }

    /// set_glyph_unicode (pdfTeX's tounicode.c): the text after the first
    /// dot is dropped; components joined by '_' map one after another;
    /// a name the table lacks is read as uniXXXX[XXXX…] or uXXXX[XX].
    /// tounicode.c: a `tfm:<tfm>/<glyph>` entry first, then the glyph name.
    pub(crate) fn get_for(&self, tfm: Option<&str>, name: &str) -> Option<std::borrow::Cow<'_, str>> {
        if !self.enabled {
            return None;
        }
        if let Some(tfm) = tfm {
            if let Some(hex) = self.mappings.get(format!("tfm:{tfm}/{name}").as_str()) {
                return Some(hex.as_str().into());
            }
        }
        self.get(name)
    }

    /// Whether \pdfgentounicode asks for ToUnicode maps.
    pub(crate) fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn get(&self, name: &str) -> Option<std::borrow::Cow<'_, str>> {
        if !self.enabled {
            return None;
        }
        let name = name.split('.').next().unwrap_or_default();
        if name.is_empty() {
            return None;
        }
        if name.contains('_') {
            let mut joined = String::new();
            for part in name.split('_') {
                joined.push_str(&self.get(part)?);
            }
            return Some(joined.into());
        }
        if let Some(hex) = self.mappings.get(name) {
            return Some(hex.as_str().into());
        }
        let valid = |scalar: u32| scalar <= 0x10FFFF && !(0xD800..=0xDFFF).contains(&scalar);
        let hex = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte));
        if let Some(digits) = name.strip_prefix("uni") {
            if digits.is_empty() || digits.len() % 4 != 0 || !hex(digits) {
                return None;
            }
            let units: Vec<u32> = digits
                .as_bytes()
                .chunks(4)
                .map(|chunk| u32::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap())
                .collect();
            return units.iter().all(|&unit| valid(unit)).then(|| digits.to_owned().into());
        }
        if let Some(digits) = name.strip_prefix('u') {
            if !(4..=6).contains(&digits.len()) || !hex(digits) {
                return None;
            }
            let scalar = u32::from_str_radix(digits, 16).ok().filter(|&scalar| valid(scalar))?;
            return unicode_hex(&format!("{scalar:X}")).ok().flatten().map(Into::into);
        }
        None
    }
}

/// UTF-16 hex for a \pdfglyphtounicode value of space-separated code
/// points; None when it maps to nothing.
fn unicode_hex(value: &str) -> Result<Option<String>, FontResourceError> {
    let mut unicode = Vec::new();
    for number in value.split_ascii_whitespace() {
        let scalar = u32::from_str_radix(number, 16).map_err(|_| FontResourceError::InvalidUnicodeMap)?;
        if let Ok(unit) = u16::try_from(scalar) {
            unicode.push(unit);
        } else {
            let scalar = char::from_u32(scalar).ok_or(FontResourceError::InvalidUnicodeMap)?;
            unicode.extend_from_slice(scalar.encode_utf16(&mut [0u16; 2]));
        }
    }
    if !unicode.is_empty() && char::decode_utf16(unicode.iter().copied()).all(|part| part.is_ok()) {
        let mut hex = String::new();
        for unit in unicode {
            write!(hex, "{unit:04X}").unwrap();
        }
        return Ok(Some(hex));
    }
    Ok(None)
}
