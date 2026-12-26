// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, sfnt.c, tt_table.c, tt_aux.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//   dvipdfmx, cidtype2.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
// Changed by TeXNova between 2026-12-17 and 2026-12-18.
//! sfnt containers as xdvipdfmx reads them (sfnt.c, tt_table.c): the
//! table directory of a TrueType, OpenType or collection face, and the
//! FontFile2 writer.

pub(crate) fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

pub(crate) fn i16_at(data: &[u8], at: usize) -> Option<i16> {
    u16_at(data, at).map(|value| value as i16)
}

pub(crate) fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*data.get(at)?, *data.get(at + 1)?, *data.get(at + 2)?, *data.get(at + 3)?]))
}

#[derive(Clone, Debug)]
pub(crate) struct Table {
    pub tag: [u8; 4],
    pub check_sum: u32,
    pub offset: usize,
    pub length: usize,
    /// Replaced contents (sfnt_set_table).
    pub data: Option<Vec<u8>>,
    pub required: bool,
}

/// One face of a font file: its table directory.
#[derive(Clone, Debug)]
pub(crate) struct Sfnt<'a> {
    pub data: &'a [u8],
    pub version: u32,
    pub tables: Vec<Table>,
    /// A collection (ttcf).
    pub collection: bool,
}

impl<'a> Sfnt<'a> {
    /// sfnt_open, ttc_read_offset and sfnt_read_table_directory.
    pub fn open(data: &'a [u8], index: u32) -> Option<Self> {
        let collection = data.get(..4)? == b"ttcf";
        let offset = if collection {
            let count = u32_at(data, 8)?;
            if index >= count {
                return None;
            }
            u32_at(data, 12 + 4 * index as usize)? as usize
        } else {
            0
        };
        let version = u32_at(data, offset)?;
        let count = usize::from(u16_at(data, offset + 4)?);
        let mut tables = Vec::with_capacity(count);
        for i in 0..count {
            let at = offset + 12 + 16 * i;
            let tag = data.get(at..at + 4)?.try_into().ok()?;
            tables.push(Table {
                tag,
                check_sum: u32_at(data, at + 4)?,
                offset: u32_at(data, at + 8)? as usize,
                length: u32_at(data, at + 12)? as usize,
                data: None,
                required: false,
            });
        }
        Some(Self { data, version, tables, collection })
    }

    pub fn find(&self, tag: &[u8; 4]) -> Option<&Table> {
        self.tables.iter().find(|table| &table.tag == tag)
    }

    /// The table's contents, as stored or replaced.
    pub fn table(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        let table = self.find(tag)?;
        match &table.data {
            Some(data) => Some(data),
            None => self.data.get(table.offset..table.offset.checked_add(table.length)?),
        }
    }

    /// The table's offset in the file (sfnt_find_table_pos), 0 if absent.
    pub fn table_pos(&self, tag: &[u8; 4]) -> usize {
        self.find(tag).map_or(0, |table| table.offset)
    }

    /// sfnt_set_table.
    pub fn set_table(&mut self, tag: &[u8; 4], data: Vec<u8>) {
        let check_sum = check_sum(&data);
        let length = data.len();
        match self.tables.iter_mut().find(|table| &table.tag == tag) {
            Some(table) => {
                table.check_sum = check_sum;
                table.offset = 0;
                table.length = length;
                table.data = Some(data);
            }
            None => self.tables.push(Table { tag: *tag, check_sum, offset: 0, length, data: Some(data), required: false }),
        }
    }

    /// sfnt_require_table: false when a table that must exist is missing.
    pub fn require(&mut self, tag: &[u8; 4], must_exist: bool) -> bool {
        match self.tables.iter_mut().find(|table| &table.tag == tag) {
            Some(table) => {
                table.required = true;
                true
            }
            None => !must_exist,
        }
    }

    /// sfnt_create_FontFile_stream: the required tables in directory order.
    pub fn font_file(&self) -> Option<Vec<u8>> {
        let kept: Vec<&Table> = self.tables.iter().filter(|table| table.required).collect();
        let count = kept.len();
        let mut out = Vec::new();
        out.extend(self.version.to_be_bytes());
        out.extend((count as u16).to_be_bytes());
        let range = max2floor(count) * 16;
        out.extend((range as u16).to_be_bytes());
        out.extend((log2floor(count) as u16).to_be_bytes());
        out.extend(((count * 16 - range) as u16).to_be_bytes());
        let mut offset = 12 + 16 * count;
        for table in &kept {
            offset = offset.next_multiple_of(4);
            out.extend(table.tag);
            out.extend(table.check_sum.to_be_bytes());
            out.extend((offset as u32).to_be_bytes());
            out.extend((table.length as u32).to_be_bytes());
            offset += table.length;
        }
        for table in &kept {
            while out.len() % 4 != 0 {
                out.push(0);
            }
            match &table.data {
                Some(data) => out.extend_from_slice(data),
                None => out.extend_from_slice(self.data.get(table.offset..table.offset.checked_add(table.length)?)?),
            }
        }
        Some(out)
    }

    /// tt_get_name.
    fn name(&self, platform: u16, encoding: u16, language: u16, id: u16) -> Option<Vec<u8>> {
        let table = self.table(b"name")?;
        let count = usize::from(u16_at(table, 2)?);
        let strings = usize::from(u16_at(table, 4)?);
        let utf16 = platform == 3 && encoding == 1 && language == 0x409 && id == 6;
        for i in 0..count {
            let at = 6 + 12 * i;
            let record = [u16_at(table, at)?, u16_at(table, at + 2)?, u16_at(table, at + 4)?, u16_at(table, at + 6)?];
            if record[0] == platform && record[1] == encoding && (language == 0xffff || record[2] == language) && record[3] == id {
                let length = usize::from(u16_at(table, at + 8)?);
                let start = strings + usize::from(u16_at(table, at + 10)?);
                let bytes = table.get(start..start + length)?;
                let name: Vec<u8> = if utf16 { bytes.chunks_exact(2).map(|pair| pair[1]).collect() } else { bytes.to_vec() };
                return (!name.is_empty()).then_some(name);
            }
        }
        None
    }

    /// tt_get_ps_fontname, then validate_name's removal of NULs.
    pub fn ps_name(&self) -> Option<String> {
        let name = self
            .name(1, 0, 0, 6)
            .or_else(|| self.name(3, 1, 0x409, 6))
            .or_else(|| self.name(3, 5, 0x412, 6))
            .or_else(|| self.name(1, 0, 0xffff, 6))
            .or_else(|| self.name(1, 0, 0, 1))?;
        let name: Vec<u8> = name.into_iter().filter(|&byte| byte != 0).collect();
        (!name.is_empty()).then(|| name.iter().map(|&byte| char::from(byte)).collect())
    }
}

fn max2floor(mut n: usize) -> usize {
    let mut value = 1;
    while n > 1 {
        n /= 2;
        value *= 2;
    }
    value
}

fn log2floor(mut n: usize) -> usize {
    let mut value = 0;
    while n > 1 {
        n /= 2;
        value += 1;
    }
    value
}

/// sfnt_calc_checksum.
pub(crate) fn check_sum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for (i, &byte) in data.iter().enumerate() {
        sum = sum.wrapping_add(u32::from(byte) << (8 * (3 - (i & 3))));
    }
    sum
}

/// The values of OS/2, head, hhea and post that xdvipdfmx reads.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Metrics {
    pub units_per_em: u16,
    pub x_min: i16,
    pub y_min: i16,
    pub x_max: i16,
    pub y_max: i16,
    pub index_to_loc: i16,
    pub ascender: i16,
    pub descender: i16,
    pub long_hor_metrics: u16,
    pub num_glyphs: u16,
    pub italic_angle: i32,
    pub fixed_pitch: bool,
    pub os2: Option<Os2>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Os2 {
    pub version: u16,
    pub avg_char_width: i16,
    pub weight_class: u16,
    pub fs_type: u16,
    pub family_class: i16,
    pub panose: [u8; 10],
    pub fs_selection: u16,
    pub typo_ascender: i16,
    pub typo_descender: i16,
    pub x_height: i16,
    pub cap_height: i16,
}

impl Sfnt<'_> {
    pub fn metrics(&self) -> Option<Metrics> {
        let head = self.table(b"head")?;
        let hhea = self.table(b"hhea")?;
        let maxp = self.table(b"maxp")?;
        let mut metrics = Metrics {
            units_per_em: u16_at(head, 18)?,
            x_min: i16_at(head, 36)?,
            y_min: i16_at(head, 38)?,
            x_max: i16_at(head, 40)?,
            y_max: i16_at(head, 42)?,
            index_to_loc: i16_at(head, 50)?,
            ascender: i16_at(hhea, 4)?,
            descender: i16_at(hhea, 6)?,
            long_hor_metrics: u16_at(hhea, 34)?,
            num_glyphs: u16_at(maxp, 4)?,
            ..Default::default()
        };
        if let Some(post) = self.table(b"post") {
            metrics.italic_angle = u32_at(post, 4)? as i32;
            metrics.fixed_pitch = u32_at(post, 12)? != 0;
        }
        if let Some(os2) = self.table(b"OS/2") {
            let version = u16_at(os2, 0)?;
            let mut panose = [0; 10];
            panose.copy_from_slice(os2.get(32..42)?);
            metrics.os2 = Some(Os2 {
                version,
                avg_char_width: i16_at(os2, 2)?,
                weight_class: u16_at(os2, 4)?,
                fs_type: u16_at(os2, 8)?,
                family_class: i16_at(os2, 30)?,
                panose,
                fs_selection: u16_at(os2, 62)?,
                typo_ascender: i16_at(os2, 68)?,
                typo_descender: i16_at(os2, 70)?,
                x_height: if version >= 2 { i16_at(os2, 86).unwrap_or(0) } else { 0 },
                cap_height: if version >= 2 { i16_at(os2, 88).unwrap_or(0) } else { 0 },
            });
        }
        Some(metrics)
    }

    /// tt_read_longMetrics of hmtx: (advance, side bearing) per glyph.
    pub fn long_metrics(&self, tag: &[u8; 4], num_glyphs: u16, long: u16) -> Option<Vec<(u16, i16)>> {
        let table = self.table(tag)?;
        let mut out = Vec::with_capacity(usize::from(num_glyphs));
        let mut last = 0;
        for gid in 0..usize::from(num_glyphs) {
            if gid < usize::from(long) {
                last = u16_at(table, 4 * gid)?;
                out.push((last, i16_at(table, 4 * gid + 2)?));
            } else {
                let at = 4 * usize::from(long) + 2 * (gid - usize::from(long));
                out.push((last, i16_at(table, at).unwrap_or(0)));
            }
        }
        Some(out)
    }
}

/// ROUND(1000 v / units_per_em, 1): PDFUNIT of tt_aux.c and cidtype2.c.
pub(crate) fn pdf_unit(value: f64, units_per_em: u16) -> f64 {
    round_to(1000.0 * value / f64::from(units_per_em), 1.0)
}

/// dpxutil's ROUND(v, acc): floor(v / acc + 0.5) * acc.
pub(crate) fn round_to(value: f64, accuracy: f64) -> f64 {
    (value / accuracy + 0.5).floor() * accuracy
}
