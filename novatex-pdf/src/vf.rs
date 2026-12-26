// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   pdfTeX, pdftex.web:
//     Copyright 1996-2026 Han The Thanh, <thanh@pdftex.org>
// Changed by TeXNova between 2026-12-16 and 2026-12-24.
//! Virtual fonts as pdfTeX reads and ships them (pdftex.web, "Virtual
//! fonts": vf_read, vf_def_font, do_vf_packet).
//!
//! A virtual font is a TFM, which the typesetter uses as any other, and a
//! VF file whose character packets are DVI commands on other fonts. The PDF
//! writer replaces each glyph of a virtual font by the glyphs and rules of
//! its packet, so only the base fonts become PDF fonts.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::font::Font;
use crate::layout::{Glyph, Mark, Missing, Page, SourceTag};
use crate::undrawn::{self, Reason};

const PRE: u8 = 247;
const POST: u8 = 248;
const VF_ID: u8 = 202;
const LONG_CHAR: u8 = 242;
const FNT_DEF1: u8 = 243;
/// do_vf_packet's recursion limit, pdfTeX's vf_max_recursion.
const MAX_RECURSION: usize = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VfError {
    /// The file is not a VF file or ends early (vf_err "bad VF file").
    Malformed,
    /// A packet command that no VF packet may hold, or a fix_word out of
    /// range.
    BadCommand(u8),
    /// A packet selects a font the VF did not define.
    UndefinedFont(u32),
    /// Packets that set characters of their own virtual font too deeply.
    Recursion,
    /// A size TeX never makes: negative, or 2048pt (2^27 sp) or more.
    BadSize(i32),
    /// The packets of a document execute more than any real fonts'.
    TooMuch,
}

impl fmt::Display for VfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => f.write_str("bad VF file"),
            Self::BadCommand(command) => write!(f, "invalid DVI command {command} in a VF packet"),
            Self::UndefinedFont(number) => write!(f, "VF packet selects undefined font {number}"),
            Self::Recursion => f.write_str("virtual font packets nest too deeply"),
            Self::BadSize(size) => write!(f, "font size {size}sp is out of range"),
            Self::TooMuch => f.write_str("the packets of virtual fonts draw too much"),
        }
    }
}

impl std::error::Error for VfError {}

/// One fnt_def of the VF preamble.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VfFontDef {
    pub number: u32,
    pub checksum: u32,
    /// The scale s, a fix_word of the virtual font's size.
    pub scale: i32,
    pub design_size: i32,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VirtualFont {
    pub design_size: i32,
    fonts: Vec<VfFontDef>,
    packets: Vec<Option<Vec<u8>>>,
}

impl VirtualFont {
    pub fn from_vf(bytes: &[u8]) -> Result<Self, VfError> {
        let mut reader = Reader { bytes, at: 0 };
        if reader.byte()? != PRE || reader.byte()? != VF_ID {
            return Err(VfError::Malformed);
        }
        let comment = usize::from(reader.byte()?);
        reader.skip(comment + 4)?;
        let design_size = reader.signed(4)?;
        let mut fonts = Vec::new();
        let mut packets = vec![None; 256];
        loop {
            match reader.byte()? {
                command @ FNT_DEF1..=246 => {
                    let number = reader.unsigned(usize::from(command - FNT_DEF1) + 1)?;
                    let checksum = reader.unsigned(4)?;
                    let scale = reader.signed(4)?;
                    let design_size = reader.signed(4)?;
                    let area = usize::from(reader.byte()?);
                    let length = usize::from(reader.byte()?);
                    let name = reader.take(area + length)?;
                    let name = String::from_utf8_lossy(&name[area..]).into_owned();
                    fonts.push(VfFontDef { number, checksum, scale, design_size, name });
                }
                LONG_CHAR => {
                    let length = reader.unsigned(4)? as usize;
                    let code = reader.unsigned(4)?;
                    reader.skip(4)?;
                    let packet = reader.take(length)?.to_vec();
                    // TeX's fonts have codes 0–255; pdfTeX ignores others.
                    if let Some(slot) = packets.get_mut(code as usize) {
                        *slot = Some(packet);
                    }
                }
                length @ 0..LONG_CHAR => {
                    let code = usize::from(reader.byte()?);
                    reader.skip(3)?;
                    packets[code] = Some(reader.take(usize::from(length))?.to_vec());
                }
                POST => break,
                _ => return Err(VfError::Malformed),
            }
        }
        Ok(Self { design_size, fonts, packets })
    }

    /// The fonts the packets select, the first being the one a packet
    /// starts with.
    pub fn fonts(&self) -> &[VfFontDef] {
        &self.fonts
    }

    /// vf_def_font: the size base font `index` is loaded at when the
    /// virtual font is used at `size`.
    pub fn base_size(&self, index: usize, size: i32) -> Result<i32, VfError> {
        store_scaled(self.fonts[index].scale, size)
    }

    pub fn has_packet(&self, code: u8) -> bool {
        self.packets[usize::from(code)].is_some()
    }

    /// The fonts (indices into VirtualFont::fonts) that the packet of
    /// `code` selects, the default first font included when it sets a
    /// character before any fnt command: the base fonts a page with this
    /// character needs.
    pub fn selected_fonts(&self, code: u8) -> Result<Vec<usize>, VfError> {
        let mut selected = Vec::new();
        let Some(bytes) = &self.packets[usize::from(code)] else { return Ok(selected) };
        let mut reader = Reader { bytes, at: 0 };
        let mut font = 0;
        while reader.at < bytes.len() {
            let command = reader.byte()?;
            let operands = match command {
                0..=127 | 138 | 141 | 142 | 147 | 152 | 161 | 166 => 0,
                128..=131 | 133..=136 => {
                    if !selected.contains(&font) {
                        selected.push(font);
                    }
                    usize::from(command - if command <= 131 { 127 } else { 132 })
                }
                132 | 137 => 8,
                143..=146 => usize::from(command - 142),
                148..=151 => usize::from(command - 147),
                153..=156 => usize::from(command - 152),
                157..=160 => usize::from(command - 156),
                162..=165 => usize::from(command - 161),
                167..=170 => usize::from(command - 166),
                171..=238 => {
                    let number = if command <= 234 {
                        u32::from(command - 171)
                    } else {
                        reader.unsigned(usize::from(command - 234))?
                    };
                    font = self.fonts.iter().position(|def| def.number == number).ok_or(VfError::UndefinedFont(number))?;
                    0
                }
                239..=242 => reader.unsigned(usize::from(command - 238))? as usize,
                _ => return Err(VfError::BadCommand(command)),
            };
            if command <= 127 && !selected.contains(&font) {
                selected.push(font);
            }
            reader.skip(operands)?;
        }
        Ok(selected)
    }
}

/// A virtual font as the pages use it: its TFM at the size it was loaded
/// at, and its base fonts at the sizes VirtualFont::base_size gives, in
/// the order of VirtualFont::fonts. A base no used packet selects
/// (VirtualFont::selected_fonts) may be None.
#[derive(Clone, Copy, Debug)]
pub struct VirtualResource<'a> {
    pub font: &'a Font,
    pub vf: &'a VirtualFont,
    pub bases: &'a [Option<&'a Font>],
}

/// 2048pt in sp: TeX refuses a font at this size or above (§1259).
pub(crate) const MAX_SIZE: i32 = 1 << 27;

/// store_scaled_f: a fix_word times a size, as TeX scales TFM dimensions
/// (§571–§572).
/// TeX's sizes are below 2048pt, so z is halved at most three times and
/// alpha stays a divisor of 256.
fn store_scaled(fix_word: i32, size: i32) -> Result<i32, VfError> {
    if !(0..MAX_SIZE).contains(&size) {
        return Err(VfError::BadSize(size));
    }
    let [a, b, c, d] = fix_word.to_be_bytes();
    let mut z = size;
    let mut alpha = 16;
    while z >= 0o40000000 {
        z /= 2;
        alpha += alpha;
    }
    let beta = 256 / alpha;
    let alpha = alpha * z;
    let sw = (((i32::from(d) * z) / 256 + i32::from(c) * z) / 256 + i32::from(b) * z) / beta;
    match a {
        0 => Ok(sw),
        255 => Ok(sw - alpha),
        _ => Err(VfError::BadCommand(a)),
    }
}

/// The commands all packets of a document may execute together: this many
/// for each mark, and EXTRA_COMMANDS more. Real packets hold a handful;
/// hostile ones that nest ten deep could otherwise draw 255^10 glyphs.
const COMMANDS_PER_MARK: usize = 64;
const EXTRA_COMMANDS: usize = 1 << 20;

/// The virtual fonts by their metrics' address, and the commands left.
struct Expansion<'r, 'a> {
    virtuals: HashMap<*const Font, &'r VirtualResource<'a>>,
    commands: usize,
    /// A form's marks are shared by the pages that show it: expanded once.
    forms: HashMap<*const Vec<Mark<'a>>, Arc<Vec<Mark<'a>>>>,
}

/// The pages with every glyph of a virtual font replaced by its packet's
/// glyphs and rules, also inside forms; other marks are kept.
pub(crate) fn expand_pages<'a>(
    pages: &[Page<'a>],
    virtuals: &[VirtualResource<'a>],
) -> Result<Vec<Page<'a>>, VfError> {
    let mut expansion = Expansion { virtuals: HashMap::new(), commands: EXTRA_COMMANDS, forms: HashMap::new() };
    for resource in virtuals {
        expansion.virtuals.entry(std::ptr::from_ref(resource.font)).or_insert(resource);
    }
    pages
        .iter()
        .map(|page| {
            let mut expanded = page.clone();
            expanded.marks = expansion.marks(&page.marks)?;
            Ok(expanded)
        })
        .collect()
}

impl<'a> Expansion<'_, 'a> {
    fn marks(&mut self, marks: &Arc<Vec<Mark<'a>>>) -> Result<Arc<Vec<Mark<'a>>>, VfError> {
        let changes = |mark: &Mark<'a>| match mark {
            Mark::Glyph { glyph, .. } => self.virtuals.contains_key(&std::ptr::from_ref(glyph.font)),
            Mark::Form { .. } => true,
            _ => false,
        };
        if !marks.iter().any(changes) {
            return Ok(marks.clone());
        }
        self.commands = self.commands.saturating_add(marks.len().saturating_mul(COMMANDS_PER_MARK));
        let mut out = Vec::with_capacity(marks.len());
        for mark in marks.iter() {
            match mark {
                &Mark::Glyph { h, v, glyph } if self.virtuals.contains_key(&std::ptr::from_ref(glyph.font)) => {
                    self.packet(glyph.font, glyph.code, h, v, 0, &mut out)?;
                }
                Mark::Form { h, v, object, marks } => {
                    let key = Arc::as_ptr(marks);
                    let expanded = match self.forms.get(&key) {
                        Some(expanded) => expanded.clone(),
                        None => {
                            let expanded = self.marks(marks)?;
                            self.forms.insert(key, expanded.clone());
                            expanded
                        }
                    };
                    out.push(Mark::Form { h: *h, v: *v, object: *object, marks: expanded });
                }
                _ => out.push(mark.clone()),
            }
        }
        Ok(Arc::new(out))
    }

    fn spend(&mut self, commands: usize) -> Result<(), VfError> {
        self.commands = self.commands.checked_sub(commands).ok_or(VfError::TooMuch)?;
        Ok(())
    }

    /// do_vf_packet: the DVI commands of one character's packet from (h, v).
    /// Moves and rules have the font's size and nothing of its expansion: an
    /// expanded virtual font only sets its base fonts expanded, as pdfTeX's.
    fn packet(
        &mut self,
        font: &Font,
        code: u8,
        h: i32,
        v: i32,
        depth: usize,
        marks: &mut Vec<Mark<'a>>,
    ) -> Result<(), VfError> {
        if depth >= MAX_RECURSION {
            return Err(VfError::Recursion);
        }
        let Some(resource) = self.virtuals.get(&std::ptr::from_ref(font)).copied() else { return Ok(()) };
        let Some(bytes) = &resource.vf.packets[usize::from(code)] else {
            // char_warning: the character is missing, nothing is set.
            marks.push(Mark::Missing(Missing { font: resource.font, code: code.into(), reason: Reason::NoPacket }));
            undrawn::missing();
            return Ok(());
        };
        let size = resource.font.size;
        let scaled = |value: i32| store_scaled(value, size);
        let mut reader = Reader { bytes, at: 0 };
        let (mut h, mut v) = (h, v);
        let (mut w, mut x, mut y, mut z) = (0, 0, 0, 0);
        let mut stack = Vec::new();
        let mut font = 0usize;
        if resource.vf.fonts.is_empty() {
            font = usize::MAX;
        }
        while reader.at < bytes.len() {
            let command = reader.byte()?;
            self.spend(1)?;
            match command {
                0..=127 | 128..=131 | 133..=136 => {
                    let (code, advance) = match command {
                        0..=127 => (command as u32, true),
                        128..=131 => (reader.unsigned(usize::from(command - 127))?, true),
                        _ => (reader.unsigned(usize::from(command - 132))?, false),
                    };
                    let base = resource
                        .bases
                        .get(font)
                        .copied()
                        .flatten()
                        .ok_or_else(|| VfError::UndefinedFont(resource.vf.fonts.get(font).map_or(u32::MAX, |def| def.number)))?;
                    // char_warning, for a font whose TFM lacks the character.
                    let missing = Mark::Missing(Missing { font: base, code, reason: Reason::NoMetrics });
                    let Ok(code) = u8::try_from(code) else {
                        marks.push(missing);
                        undrawn::missing();
                        continue;
                    };
                    let width = if self.virtuals.contains_key(&std::ptr::from_ref(base)) {
                        self.packet(base, code, h, v, depth + 1, marks)?;
                        base.glyph(code).map(|glyph| glyph.width)
                    } else {
                        let glyph = base.glyph(code);
                        marks.push(match glyph {
                            Some(_) => Mark::Glyph { h, v, glyph: Glyph { font: base, code, source: SourceTag::NONE } },
                            None => {
                                undrawn::missing();
                                missing
                            }
                        });
                        glyph.map(|glyph| glyph.width)
                    };
                    if advance {
                        h = h.wrapping_add(width.unwrap_or(0));
                    }
                }
                132 | 137 => {
                    let height = scaled(reader.signed(4)?)?;
                    let width = scaled(reader.signed(4)?)?;
                    if height > 0 && width > 0 {
                        marks.push(Mark::Rule { h, v, width, height, source: SourceTag::NONE });
                    }
                    if command == 132 {
                        h = h.wrapping_add(width);
                    }
                }
                138 => {}
                141 => stack.push((h, v, w, x, y, z)),
                142 => (h, v, w, x, y, z) = stack.pop().ok_or(VfError::BadCommand(command))?,
                143..=146 => h = h.wrapping_add(scaled(reader.signed(usize::from(command - 142))?)?),
                147 => h = h.wrapping_add(w),
                148..=151 => {
                    w = scaled(reader.signed(usize::from(command - 147))?)?;
                    h = h.wrapping_add(w);
                }
                152 => h = h.wrapping_add(x),
                153..=156 => {
                    x = scaled(reader.signed(usize::from(command - 152))?)?;
                    h = h.wrapping_add(x);
                }
                157..=160 => v = v.wrapping_add(scaled(reader.signed(usize::from(command - 156))?)?),
                161 => v = v.wrapping_add(y),
                162..=165 => {
                    y = scaled(reader.signed(usize::from(command - 161))?)?;
                    v = v.wrapping_add(y);
                }
                166 => v = v.wrapping_add(z),
                167..=170 => {
                    z = scaled(reader.signed(usize::from(command - 166))?)?;
                    v = v.wrapping_add(z);
                }
                171..=234 | 235..=238 => {
                    let number = if command <= 234 {
                        u32::from(command - 171)
                    } else {
                        reader.unsigned(usize::from(command - 234))?
                    };
                    font = resource
                        .vf
                        .fonts
                        .iter()
                        .position(|def| def.number == number)
                        .ok_or(VfError::UndefinedFont(number))?;
                    self.spend(font / 64)?;
                }
                239..=242 => {
                    // pdfTeX's vf_special: the text goes out as a \special at
                    // (h, v).
                    let length = reader.unsigned(usize::from(command - 238))? as usize;
                    let text = reader.take(length)?;
                    self.spend(length / 64)?;
                    marks.push(Mark::Special { h, v, text: Arc::from(text) });
                }
                _ => return Err(VfError::BadCommand(command)),
            }
        }
        Ok(())
    }
}

struct Reader<'b> {
    bytes: &'b [u8],
    at: usize,
}

impl<'b> Reader<'b> {
    fn take(&mut self, count: usize) -> Result<&'b [u8], VfError> {
        let end = self.at.checked_add(count).filter(|end| *end <= self.bytes.len()).ok_or(VfError::Malformed)?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn skip(&mut self, count: usize) -> Result<(), VfError> {
        self.take(count).map(|_| ())
    }

    fn byte(&mut self) -> Result<u8, VfError> {
        Ok(self.take(1)?[0])
    }

    fn unsigned(&mut self, count: usize) -> Result<u32, VfError> {
        Ok(self.take(count)?.iter().fold(0u32, |value, byte| value << 8 | u32::from(*byte)))
    }

    fn signed(&mut self, count: usize) -> Result<i32, VfError> {
        let bytes = self.take(count)?;
        let first = i32::from(bytes[0] as i8);
        Ok(bytes[1..].iter().fold(first, |value, byte| value << 8 | i32::from(*byte)))
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    /// TeX never makes a font of 2048pt or more; such a size is refused
    /// instead of dividing by zero.
    #[test]
    fn a_size_of_2048pt_is_refused() {
        assert!(store_scaled(1 << 20, MAX_SIZE - 1).is_ok());
        for size in [MAX_SIZE, i32::MAX, -1] {
            assert!(matches!(store_scaled(1 << 20, size), Err(VfError::BadSize(s)) if s == size), "{size}");
        }
    }
}
