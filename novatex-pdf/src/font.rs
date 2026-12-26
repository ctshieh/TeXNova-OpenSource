// SPDX-License-Identifier: GPL-2.0-or-later
//
// Adapted to Rust from parts of tex.web (TeX), whose own notice is:
//   This program is copyright (C) 1982 by D. E. Knuth; all rights are reserved.
//   Modifications are permitted, but only if the resulting file is not
//   named tex.web.
// This file is not tex.web.
// Changed by TeXNova between 2026-12-16 and 2026-12-24.
#![allow(dead_code)]
//! TeX WEB §30. Parse the metrics used by box packing and DVI positioning.

use crate::scaled::UNITY;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Dimensions {
    pub width: i32,
    pub height: i32,
    pub depth: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FontError {
    MalformedMetric,
    InvalidSize,
}

#[derive(Clone, Copy, Debug)]
pub enum Size {
    Design,
    At(i32),
    Scaled(u16),
}

#[derive(Debug)]
pub struct Font {
    pub(crate) checksum: [u8; 4],
    pub(crate) design_size: i32,
    pub(crate) size: i32,
    glyphs: [Option<Dimensions>; 256],
    parameters: Vec<i32>,
    ligature_entry: [Option<usize>; 256],
    ligature_program: Vec<[u8; 4]>,
    kerns: Vec<i32>,
    /// char_italic, char_tag and rem_byte of each character (TeX WEB §543–§545).
    italics: [i32; 256],
    tags: [(u8, u8); 256],
    /// Extensible recipes (top, mid, bot, rep), §546.
    extensibles: Vec<[u8; 4]>,
    /// Each character's width as the TFM's fix_word (xdvipdfmx's sqxfw).
    fix_widths: [i32; 256],
}

/// char_tag values (TeX WEB §544).
pub const NO_TAG: u8 = 0;
pub const LIG_TAG: u8 = 1;
pub const LIST_TAG: u8 = 2;
pub const EXT_TAG: u8 = 3;

/// A font without characters: what fam_fnt gives the TFM code of
/// mlist_to_hlist for a native font, whose char_info is null_character.
pub(crate) static EMPTY: Font = Font {
    checksum: [0; 4],
    design_size: 0,
    size: 0,
    glyphs: [None; 256],
    parameters: Vec::new(),
    ligature_entry: [None; 256],
    ligature_program: Vec::new(),
    kerns: Vec::new(),
    italics: [0; 256],
    tags: [(0, 0); 256],
    extensibles: Vec::new(),
    fix_widths: [0; 256],
};

impl Font {
    /// A font from the metrics the engine loaded, as an NTPF FONT record
    /// carries them.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        checksum: [u8; 4],
        design_size: i32,
        size: i32,
        glyphs: [Option<Dimensions>; 256],
        parameters: Vec<i32>,
        italics: [i32; 256],
        tags: [(u8, u8); 256],
        extensibles: Vec<[u8; 4]>,
        fix_widths: [i32; 256],
    ) -> Self {
        Self {
            checksum,
            design_size,
            size,
            glyphs,
            parameters,
            ligature_entry: [None; 256],
            ligature_program: Vec::new(),
            kerns: Vec::new(),
            italics,
            tags,
            extensibles,
            fix_widths,
        }
    }

    /// Loads metric tables. The ligature program and extensible glyph recipes
    /// are not interpreted here. Callers must supply shaped glyph codes.
    pub fn from_tfm(bytes: &[u8], requested_size: Size) -> Result<Self, FontError> {
        let mut fields = [0usize; 12];
        for (field, chunk) in fields.iter_mut().zip(
            bytes
                .get(..24)
                .ok_or(FontError::MalformedMetric)?
                .chunks_exact(2),
        ) {
            *field = usize::from(u16::from_be_bytes([chunk[0], chunk[1]]));
            if *field >= 32_768 {
                return Err(FontError::MalformedMetric);
            }
        }
        let [lf, lh, bc, ec, nw, nh, nd, ni, nl, nk, ne, np] = fields;
        if lh < 2 || bc > ec + 1 || ec > 255 || [nw, nh, nd, ni].contains(&0) {
            return Err(FontError::MalformedMetric);
        }
        let character_count = ec + 1 - bc;
        if lf != 6 + lh + character_count + nw + nh + nd + ni + nl + nk + ne + np {
            return Err(FontError::MalformedMetric);
        }

        let table = bytes.get(..4 * lf).ok_or(FontError::MalformedMetric)?;
        let word = |index: usize| {
            let location = index * 4;
            [
                table[location],
                table[location + 1],
                table[location + 2],
                table[location + 3],
            ]
        };
        let checksum = word(6);
        let design_size = i32::from_be_bytes(word(7)) >> 4;
        if design_size < UNITY {
            return Err(FontError::MalformedMetric);
        }
        let size = match requested_size {
            Size::Design => design_size,
            Size::At(size) => size,
            Size::Scaled(scale) if (1..=32_768).contains(&scale) => {
                i32::try_from(i64::from(design_size) * i64::from(scale) / 1000)
                    .map_err(|_| FontError::InvalidSize)?
            }
            Size::Scaled(_) => return Err(FontError::InvalidSize),
        };
        if !(1..(1 << 27)).contains(&size) {
            return Err(FontError::InvalidSize);
        }

        let character_base = 6 + lh;
        let width_base = character_base + character_count;
        let height_base = width_base + nw;
        let depth_base = height_base + nh;
        let italic_base = depth_base + nd;
        let ligature_base = italic_base + ni;
        let parameter_base = ligature_base + nl + nk + ne;
        let scale = MetricScale::new(size);
        let dimensions = (width_base..ligature_base)
            .map(|index| scale.fix_word(word(index)))
            .collect::<Result<Vec<_>, _>>()?;
        let metric = |index: usize| dimensions[index - width_base];
        if [width_base, height_base, depth_base, italic_base]
            .iter()
            .any(|&base| metric(base) != 0)
        {
            return Err(FontError::MalformedMetric);
        }

        let mut glyphs = [None; 256];
        let mut ligature_entry = [None; 256];
        let mut italics = [0; 256];
        let mut tags = [(NO_TAG, 0u8); 256];
        let mut fix_widths = [0; 256];
        for (offset, glyph) in glyphs[bc..ec + 1].iter_mut().enumerate() {
            let [width, height_depth, italic_tag, remainder] = word(character_base + offset);
            let w = usize::from(width);
            let h = usize::from(height_depth >> 4);
            let d = usize::from(height_depth & 15);
            if w >= nw || h >= nh || d >= nd || usize::from(italic_tag >> 2) >= ni {
                return Err(FontError::MalformedMetric);
            }
            if italic_tag & 3 == 1 {
                let program_index = usize::from(remainder);
                if program_index >= nl {
                    return Err(FontError::MalformedMetric);
                }
                ligature_entry[bc + offset] = Some(program_index);
            }
            italics[bc + offset] = metric(italic_base + usize::from(italic_tag >> 2));
            tags[bc + offset] = (italic_tag & 3, remainder);
            if w != 0 {
                fix_widths[bc + offset] = i32::from_be_bytes(word(width_base + w));
                *glyph = Some(Dimensions {
                    width: metric(width_base + w),
                    height: metric(height_base + h),
                    depth: metric(depth_base + d),
                });
            }
        }

        let mut parameters = vec![0; np.max(7)];
        if np != 0 {
            parameters[0] = i32::from_be_bytes(word(parameter_base)) >> 4;
        }
        for (index, parameter) in parameters.iter_mut().enumerate().take(np).skip(1) {
            *parameter = scale.fix_word(word(parameter_base + index))?;
        }

        let ligature_program = (ligature_base..ligature_base + nl).map(word).collect();
        let kerns = (ligature_base + nl..ligature_base + nl + nk)
            .map(|index| scale.fix_word(word(index)))
            .collect::<Result<Vec<_>, _>>()?;
        let extensibles = (ligature_base + nl + nk..ligature_base + nl + nk + ne).map(word).collect();

        Ok(Self {
            checksum,
            design_size,
            size,
            glyphs,
            parameters,
            ligature_entry,
            ligature_program,
            kerns,
            italics,
            tags,
            extensibles,
            fix_widths,
        })
    }

    /// The first instruction of a character's lig/kern program after a
    /// restart (TeX WEB §557, §909); None without a lig_tag.
    pub(crate) fn lig_kern_start(&self, code: u8) -> Option<usize> {
        let location = self.ligature_entry[usize::from(code)]?;
        let [skip, _, operation, remainder] = self.lig_kern_step(location);
        Some(if skip > 128 {
            usize::from(u16::from_be_bytes([operation, remainder]))
        } else {
            location
        })
    }

    /// A lig/kern instruction (skip, next, op, remainder); a stop past the end.
    pub(crate) fn lig_kern_step(&self, location: usize) -> [u8; 4] {
        self.ligature_program
            .get(location)
            .copied()
            .unwrap_or([128, 0, 0, 0])
    }

    /// char_kern of a kern instruction (§557).
    pub(crate) fn lig_kern_kern(&self, [_, _, operation, remainder]: [u8; 4]) -> i32 {
        let index = usize::from(u16::from_be_bytes([operation.wrapping_sub(128), remainder]));
        self.kerns.get(index).copied().unwrap_or(0)
    }

    /// bchar_label (§574): the right-boundary lig/kern program, if any.
    pub(crate) fn bchar_label(&self) -> Option<usize> {
        let last = self.ligature_program.last()?;
        (last[0] == 255).then(|| usize::from(u16::from_be_bytes([last[2], last[3]])))
    }

    /// font_bchar (§576): the boundary character, or 256 (non_char).
    pub(crate) fn boundary_char(&self) -> u16 {
        match self.ligature_program.first() {
            Some(first) if first[0] == 255 => u16::from(first[1]),
            _ => 256,
        }
    }

    /// The font expanded by `amount` thousandths (NTPF 1.3 FONT_EXPAND):
    /// widths and italic corrections times (1000 + amount) / 1000,
    /// rounded half away from zero; everything else as it is. Without the
    /// lig/kern program and what the PDF does not use: a job can have
    /// thousands of these for one TFM.
    pub(crate) fn expanded(&self, amount: i32) -> Self {
        let scale = |value: i32| crate::pdf::round_xn_over_d(i64::from(value), i64::from(1000 + amount), 1000) as i32;
        let mut glyphs = self.glyphs;
        for glyph in glyphs.iter_mut().flatten() {
            glyph.width = scale(glyph.width);
        }
        let mut italics = self.italics;
        for italic in italics.iter_mut() {
            *italic = scale(*italic);
        }
        Self {
            checksum: self.checksum,
            design_size: self.design_size,
            size: self.size,
            glyphs,
            parameters: self.parameters.iter().take(7).copied().collect(),
            ligature_entry: [None; 256],
            ligature_program: Vec::new(),
            kerns: Vec::new(),
            italics,
            tags: self.tags,
            extensibles: Vec::new(),
            fix_widths: self.fix_widths,
        }
    }

    /// char_width, zero for a missing character.
    pub(crate) fn char_width(&self, code: u8) -> i32 {
        self.glyphs[usize::from(code)].map_or(0, |glyph| glyph.width)
    }

    /// char_italic (§554); zero for a missing character.
    pub fn char_italic(&self, code: u8) -> i32 {
        if self.glyphs[usize::from(code)].is_some() {
            self.italics[usize::from(code)]
        } else {
            0
        }
    }

    /// char_tag and rem_byte (§544–§545).
    pub fn char_tag(&self, code: u8) -> (u8, u8) {
        self.tags[usize::from(code)]
    }

    /// An extensible recipe [top, mid, bot, rep] (§546).
    pub fn extensible(&self, index: u8) -> [u8; 4] {
        self.extensibles.get(usize::from(index)).copied().unwrap_or([0; 4])
    }

    /// The character's width as the TFM's fix_word, 0 without one.
    pub(crate) fn fix_width(&self, code: u8) -> i32 {
        self.fix_widths[usize::from(code)]
    }

    pub fn glyph(&self, code: u8) -> Option<Dimensions> {
        self.glyphs[usize::from(code)]
    }

    /// Fontdimen indices start at 1. Missing parameters up to 7 are zero,
    /// as in TeX's font loader.
    pub fn parameter(&self, number: usize) -> Option<i32> {
        self.parameters.get(number.checked_sub(1)?).copied()
    }

    /// All fontdimen values, at least seven.
    /// The size the font was loaded at, in sp.
    pub fn size(&self) -> i32 {
        self.size
    }

    pub fn parameters(&self) -> &[i32] {
        &self.parameters
    }
}

struct MetricScale {
    z: i32,
    alpha: i32,
    beta: i32,
}

impl MetricScale {
    fn new(mut z: i32) -> Self {
        let mut alpha = 16;
        while z >= 1 << 23 {
            z /= 2;
            alpha *= 2;
        }
        Self {
            z,
            alpha: alpha * z,
            beta: 256 / alpha,
        }
    }

    fn fix_word(&self, [sign, b, c, d]: [u8; 4]) -> Result<i32, FontError> {
        let sw = (((i32::from(d) * self.z / 256 + i32::from(c) * self.z) / 256)
            + i32::from(b) * self.z)
            / self.beta;
        match sign {
            0 => Ok(sw),
            255 => Ok(sw - self.alpha),
            _ => Err(FontError::MalformedMetric),
        }
    }
}
