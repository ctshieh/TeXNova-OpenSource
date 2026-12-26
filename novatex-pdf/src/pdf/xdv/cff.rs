// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, cff.c, cff_dict.c, cff_stdstr.h:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
// Changed by TeXNova between 2026-12-17 and 2026-12-24.
//! CFF fonts as xdvipdfmx reads and writes them (cff.c, cff_dict.c,
//! cff_stdstr.h): INDEXes, DICTs, charsets and FDSelect of the "CFF "
//! table of an OpenType font, and their packing for a subset.

pub(crate) const CFF_STDSTR_MAX: usize = 391;

pub(crate) const FONTTYPE_CIDFONT: u32 = 1 << 0;
pub(crate) const FONTTYPE_FONT: u32 = 1 << 1;
pub(crate) const ENCODING_STANDARD: u32 = 1 << 3;
pub(crate) const ENCODING_EXPERT: u32 = 1 << 4;
pub(crate) const CHARSETS_ISOADOBE: u32 = 1 << 5;
pub(crate) const CHARSETS_EXPERT: u32 = 1 << 6;
pub(crate) const CHARSETS_EXPSUB: u32 = 1 << 7;
pub(crate) const HAVE_STANDARD_CHARSETS: u32 = CHARSETS_ISOADOBE | CHARSETS_EXPERT | CHARSETS_EXPSUB;

pub(crate) const CFF_DEFAULTWIDTHX_DEFAULT: f64 = 0.0;
pub(crate) const CFF_NOMINALWIDTHX_DEFAULT: f64 = 0.0;

/// cff_stdstr.h: the CFF standard strings.
pub(crate) const STD_STRINGS: [&str; CFF_STDSTR_MAX] = [
    ".notdef", "space", "exclam", "quotedbl", "numbersign", "dollar", "percent", "ampersand",
    "quoteright", "parenleft", "parenright", "asterisk", "plus", "comma", "hyphen", "period",
    "slash", "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    "colon", "semicolon", "less", "equal", "greater", "question", "at", "A", "B", "C", "D", "E",
    "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X",
    "Y", "Z", "bracketleft", "backslash", "bracketright", "asciicircum", "underscore", "quoteleft",
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u", "v", "w", "x", "y", "z", "braceleft", "bar", "braceright", "asciitilde", "exclamdown",
    "cent", "sterling", "fraction", "yen", "florin", "section", "currency", "quotesingle",
    "quotedblleft", "guillemotleft", "guilsinglleft", "guilsinglright", "fi", "fl", "endash",
    "dagger", "daggerdbl", "periodcentered", "paragraph", "bullet", "quotesinglbase",
    "quotedblbase", "quotedblright", "guillemotright", "ellipsis", "perthousand", "questiondown",
    "grave", "acute", "circumflex", "tilde", "macron", "breve", "dotaccent", "dieresis", "ring",
    "cedilla", "hungarumlaut", "ogonek", "caron", "emdash", "AE", "ordfeminine", "Lslash", "Oslash",
    "OE", "ordmasculine", "ae", "dotlessi", "lslash", "oslash", "oe", "germandbls", "onesuperior",
    "logicalnot", "mu", "trademark", "Eth", "onehalf", "plusminus", "Thorn", "onequarter", "divide",
    "brokenbar", "degree", "thorn", "threequarters", "twosuperior", "registered", "minus", "eth",
    "multiply", "threesuperior", "copyright", "Aacute", "Acircumflex", "Adieresis", "Agrave",
    "Aring", "Atilde", "Ccedilla", "Eacute", "Ecircumflex", "Edieresis", "Egrave", "Iacute",
    "Icircumflex", "Idieresis", "Igrave", "Ntilde", "Oacute", "Ocircumflex", "Odieresis", "Ograve",
    "Otilde", "Scaron", "Uacute", "Ucircumflex", "Udieresis", "Ugrave", "Yacute", "Ydieresis",
    "Zcaron", "aacute", "acircumflex", "adieresis", "agrave", "aring", "atilde", "ccedilla",
    "eacute", "ecircumflex", "edieresis", "egrave", "iacute", "icircumflex", "idieresis", "igrave",
    "ntilde", "oacute", "ocircumflex", "odieresis", "ograve", "otilde", "scaron", "uacute",
    "ucircumflex", "udieresis", "ugrave", "yacute", "ydieresis", "zcaron", "exclamsmall",
    "Hungarumlautsmall", "dollaroldstyle", "dollarsuperior", "ampersandsmall", "Acutesmall",
    "parenleftsuperior", "parenrightsuperior", "twodotenleader", "onedotenleader", "zerooldstyle",
    "oneoldstyle", "twooldstyle", "threeoldstyle", "fouroldstyle", "fiveoldstyle", "sixoldstyle",
    "sevenoldstyle", "eightoldstyle", "nineoldstyle", "commasuperior", "threequartersemdash",
    "periodsuperior", "questionsmall", "asuperior", "bsuperior", "centsuperior", "dsuperior",
    "esuperior", "isuperior", "lsuperior", "msuperior", "nsuperior", "osuperior", "rsuperior",
    "ssuperior", "tsuperior", "ff", "ffi", "ffl", "parenleftinferior", "parenrightinferior",
    "Circumflexsmall", "hyphensuperior", "Gravesmall", "Asmall", "Bsmall", "Csmall", "Dsmall",
    "Esmall", "Fsmall", "Gsmall", "Hsmall", "Ismall", "Jsmall", "Ksmall", "Lsmall", "Msmall",
    "Nsmall", "Osmall", "Psmall", "Qsmall", "Rsmall", "Ssmall", "Tsmall", "Usmall", "Vsmall",
    "Wsmall", "Xsmall", "Ysmall", "Zsmall", "colonmonetary", "onefitted", "rupiah", "Tildesmall",
    "exclamdownsmall", "centoldstyle", "Lslashsmall", "Scaronsmall", "Zcaronsmall", "Dieresissmall",
    "Brevesmall", "Caronsmall", "Dotaccentsmall", "Macronsmall", "figuredash", "hypheninferior",
    "Ogoneksmall", "Ringsmall", "Cedillasmall", "questiondownsmall", "oneeighth", "threeeighths",
    "fiveeighths", "seveneighths", "onethird", "twothirds", "zerosuperior", "foursuperior",
    "fivesuperior", "sixsuperior", "sevensuperior", "eightsuperior", "ninesuperior", "zeroinferior",
    "oneinferior", "twoinferior", "threeinferior", "fourinferior", "fiveinferior", "sixinferior",
    "seveninferior", "eightinferior", "nineinferior", "centinferior", "dollarinferior",
    "periodinferior", "commainferior", "Agravesmall", "Aacutesmall", "Acircumflexsmall",
    "Atildesmall", "Adieresissmall", "Aringsmall", "AEsmall", "Ccedillasmall", "Egravesmall",
    "Eacutesmall", "Ecircumflexsmall", "Edieresissmall", "Igravesmall", "Iacutesmall",
    "Icircumflexsmall", "Idieresissmall", "Ethsmall", "Ntildesmall", "Ogravesmall", "Oacutesmall",
    "Ocircumflexsmall", "Otildesmall", "Odieresissmall", "OEsmall", "Oslashsmall", "Ugravesmall",
    "Uacutesmall", "Ucircumflexsmall", "Udieresissmall", "Yacutesmall", "Thornsmall",
    "Ydieresissmall", "001.000", "001.001", "001.002", "001.003", "Black", "Bold", "Book", "Light",
    "Medium", "Regular", "Roman", "Semibold",
];

/// A byte cursor over the font file (the FILE * of cff.c).
#[derive(Clone, Copy)]
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn byte(&mut self) -> Option<u8> {
        let value = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(value)
    }

    fn pair(&mut self) -> Option<u16> {
        Some(u16::from(self.byte()?) << 8 | u16::from(self.byte()?))
    }

    /// get_unsigned.
    fn unsigned(&mut self, n: u8) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..n {
            value = value.wrapping_mul(0x100).wrapping_add(u32::from(self.byte()?));
        }
        Some(value)
    }

    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let slice = self.data.get(self.pos..self.pos.checked_add(len)?)?;
        self.pos += len;
        Some(slice)
    }
}

/// cff_index: `count` objects; `offset` has count + 1 entries (1-based
/// into `data`), or none when count is 0.
#[derive(Clone, Debug, Default)]
pub(crate) struct CffIndex {
    pub count: u16,
    pub offset: Vec<u32>,
    pub data: Vec<u8>,
}

impl CffIndex {
    /// cff_new_index.
    pub fn new(count: u16) -> Self {
        let offset = if count > 0 {
            let mut offset = vec![0; usize::from(count) + 1];
            offset[0] = 1;
            offset
        } else {
            Vec::new()
        };
        Self { count, offset, data: Vec::new() }
    }

    /// Object `i`.
    pub fn get(&self, i: usize) -> Option<&[u8]> {
        let start = usize::try_from(*self.offset.get(i)?).ok()?.checked_sub(1)?;
        let end = usize::try_from(*self.offset.get(i + 1)?).ok()?.checked_sub(1)?;
        self.data.get(start..end)
    }

    fn data_len(&self) -> u32 {
        self.offset[usize::from(self.count)] - 1
    }

    fn offsize(&self) -> u8 {
        let datalen = self.data_len();
        if datalen < 0xff {
            1
        } else if datalen < 0xffff {
            2
        } else if datalen < 0xff_ffff {
            3
        } else {
            4
        }
    }

    /// cff_index_size.
    pub fn size(&self) -> usize {
        if self.count > 0 {
            3 + usize::from(self.offsize()) * (usize::from(self.count) + 1) + self.data_len() as usize
        } else {
            2
        }
    }

    /// cff_pack_index.
    pub fn pack(&self, dest: &mut Vec<u8>) -> Option<usize> {
        if self.count < 1 {
            dest.extend([0, 0]);
            return Some(2);
        }
        let len = self.size();
        dest.extend(self.count.to_be_bytes());
        let offsize = self.offsize();
        dest.push(offsize);
        for &offset in &self.offset[..=usize::from(self.count)] {
            dest.extend(&offset.to_be_bytes()[4 - usize::from(offsize)..]);
        }
        dest.extend_from_slice(self.data.get(..self.data_len() as usize)?);
        Some(len)
    }
}

/// cff_get_index_header: the count and offsets, leaving the cursor at the
/// object data.
fn get_index_header(cursor: &mut Cursor<'_>) -> Option<CffIndex> {
    let count = cursor.pair()?;
    if count == 0 {
        return Some(CffIndex::default());
    }
    let offsize = cursor.byte()?;
    if !(1..=4).contains(&offsize) {
        return None;
    }
    let mut offset = vec![0u32; usize::from(count) + 1];
    for slot in offset.iter_mut().take(usize::from(count)) {
        *slot = cursor.unsigned(offsize)?;
    }
    if count == 0xffff {
        cursor.pos += usize::from(offsize);
    } else {
        offset[usize::from(count)] = cursor.unsigned(offsize)?;
    }
    if offset[0] != 1 {
        return None;
    }
    Some(CffIndex { count, offset, data: Vec::new() })
}

/// cff_get_index.
fn get_index(cursor: &mut Cursor<'_>) -> Option<CffIndex> {
    let count = cursor.pair()?;
    if count == 0 {
        return Some(CffIndex::default());
    }
    let offsize = cursor.byte()?;
    if !(1..=4).contains(&offsize) {
        return None;
    }
    let mut offset = Vec::with_capacity(usize::from(count) + 1);
    for _ in 0..=usize::from(count) {
        offset.push(cursor.unsigned(offsize)?);
    }
    if offset[0] != 1 {
        return None;
    }
    let length = offset[usize::from(count)].checked_sub(offset[0])? as usize;
    let data = cursor.bytes(length)?.to_vec();
    Some(CffIndex { count, offset, data })
}

// ---------------------------------------------------------------------
// DICT (cff_dict.c)

const CFF_TYPE_NUMBER: u32 = (1 << 0) | (1 << 1);
const CFF_TYPE_BOOLEAN: u32 = 1 << 2;
const CFF_TYPE_SID: u32 = 1 << 3;
const CFF_TYPE_ARRAY: u32 = 1 << 4;
const CFF_TYPE_DELTA: u32 = 1 << 5;
const CFF_TYPE_ROS: u32 = 1 << 6;
const CFF_TYPE_OFFSET: u32 = 1 << 7;
const CFF_TYPE_SZOFF: u32 = 1 << 8;

const CFF_LAST_DICT_OP1: usize = 22;
const CFF_LAST_DICT_OP2: usize = 39;
const CFF_LAST_DICT_OP: usize = CFF_LAST_DICT_OP1 + CFF_LAST_DICT_OP2;

/// dict_operator: (opname, argtype) by operator id.
const DICT_OPERATOR: [(Option<&str>, u32); CFF_LAST_DICT_OP] = [
    (Some("version"), CFF_TYPE_SID),
    (Some("Notice"), CFF_TYPE_SID),
    (Some("FullName"), CFF_TYPE_SID),
    (Some("FamilyName"), CFF_TYPE_SID),
    (Some("Weight"), CFF_TYPE_SID),
    (Some("FontBBox"), CFF_TYPE_ARRAY),
    (Some("BlueValues"), CFF_TYPE_DELTA),
    (Some("OtherBlues"), CFF_TYPE_DELTA),
    (Some("FamilyBlues"), CFF_TYPE_DELTA),
    (Some("FamilyOtherBlues"), CFF_TYPE_DELTA),
    (Some("StdHW"), CFF_TYPE_NUMBER),
    (Some("StdVW"), CFF_TYPE_NUMBER),
    (None, u32::MAX),
    (Some("UniqueID"), CFF_TYPE_NUMBER),
    (Some("XUID"), CFF_TYPE_ARRAY),
    (Some("charset"), CFF_TYPE_OFFSET),
    (Some("Encoding"), CFF_TYPE_OFFSET),
    (Some("CharStrings"), CFF_TYPE_OFFSET),
    (Some("Private"), CFF_TYPE_SZOFF),
    (Some("Subrs"), CFF_TYPE_OFFSET),
    (Some("defaultWidthX"), CFF_TYPE_NUMBER),
    (Some("nominalWidthX"), CFF_TYPE_NUMBER),
    (Some("Copyright"), CFF_TYPE_SID),
    (Some("IsFixedPitch"), CFF_TYPE_BOOLEAN),
    (Some("ItalicAngle"), CFF_TYPE_NUMBER),
    (Some("UnderlinePosition"), CFF_TYPE_NUMBER),
    (Some("UnderlineThickness"), CFF_TYPE_NUMBER),
    (Some("PaintType"), CFF_TYPE_NUMBER),
    (Some("CharstringType"), CFF_TYPE_NUMBER),
    (Some("FontMatrix"), CFF_TYPE_ARRAY),
    (Some("StrokeWidth"), CFF_TYPE_NUMBER),
    (Some("BlueScale"), CFF_TYPE_NUMBER),
    (Some("BlueShift"), CFF_TYPE_NUMBER),
    (Some("BlueFuzz"), CFF_TYPE_NUMBER),
    (Some("StemSnapH"), CFF_TYPE_DELTA),
    (Some("StemSnapV"), CFF_TYPE_DELTA),
    (Some("ForceBold"), CFF_TYPE_BOOLEAN),
    (None, u32::MAX),
    (None, u32::MAX),
    (Some("LanguageGroup"), CFF_TYPE_NUMBER),
    (Some("ExpansionFactor"), CFF_TYPE_NUMBER),
    (Some("InitialRandomSeed"), CFF_TYPE_NUMBER),
    (Some("SyntheticBase"), CFF_TYPE_NUMBER),
    (Some("PostScript"), CFF_TYPE_SID),
    (Some("BaseFontName"), CFF_TYPE_SID),
    (Some("BaseFontBlend"), CFF_TYPE_DELTA),
    (None, u32::MAX),
    (None, u32::MAX),
    (None, u32::MAX),
    (None, u32::MAX),
    (None, u32::MAX),
    (None, u32::MAX),
    (Some("ROS"), CFF_TYPE_ROS),
    (Some("CIDFontVersion"), CFF_TYPE_NUMBER),
    (Some("CIDFontRevision"), CFF_TYPE_NUMBER),
    (Some("CIDFontType"), CFF_TYPE_NUMBER),
    (Some("CIDCount"), CFF_TYPE_NUMBER),
    (Some("UIDBase"), CFF_TYPE_NUMBER),
    (Some("FDArray"), CFF_TYPE_OFFSET),
    (Some("FDSelect"), CFF_TYPE_OFFSET),
    (Some("FontName"), CFF_TYPE_SID),
];

/// cff_dict_entry: a removed entry keeps its place with no values.
#[derive(Clone, Debug)]
pub(crate) struct DictEntry {
    pub id: usize,
    pub values: Vec<f64>,
}

impl DictEntry {
    fn key(&self) -> &'static str {
        DICT_OPERATOR[self.id].0.unwrap_or("")
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CffDict {
    pub entries: Vec<DictEntry>,
}

const CFF_DICT_STACK_LIMIT: usize = 64;

/// get_integer of cff_dict.c; `pos` is at b0.
fn dict_integer(data: &[u8], pos: &mut usize) -> Option<f64> {
    let end = data.len();
    let b0 = data[*pos];
    *pos += 1;
    let at = |i: usize| data.get(i).copied();
    let result: i32 = if b0 == 28 && *pos + 2 < end {
        let r = i32::from(at(*pos)?) * 256 + i32::from(at(*pos + 1)?);
        *pos += 2;
        if r > 0x7fff {
            r - 0x10000
        } else {
            r
        }
    } else if b0 == 29 && *pos + 4 < end {
        let mut r = i32::from(at(*pos)?);
        *pos += 1;
        if r > 0x7f {
            r -= 0x100;
        }
        for _ in 0..3 {
            r = r.wrapping_mul(256).wrapping_add(i32::from(at(*pos)?));
            *pos += 1;
        }
        r
    } else if (32..=246).contains(&b0) {
        i32::from(b0) - 139
    } else if (247..=250).contains(&b0) {
        let b1 = at(*pos)?;
        *pos += 1;
        (i32::from(b0) - 247) * 256 + i32::from(b1) + 108
    } else if (251..=254).contains(&b0) {
        let b1 = at(*pos)?;
        *pos += 1;
        -(i32::from(b0) - 251) * 256 - i32::from(b1) - 108
    } else {
        return None;
    };
    Some(f64::from(result))
}

/// get_real of cff_dict.c: the nibbles, then strtod.
fn dict_real(data: &[u8], pos: &mut usize) -> Option<f64> {
    let end = data.len();
    if data[*pos] != 30 || *pos + 1 >= end {
        return None;
    }
    *pos += 1;
    let mut text = String::new();
    let mut nibble = 0u8;
    let mut position = 0usize;
    let mut fail = false;
    while !fail && *pos < end {
        if position % 2 == 1 {
            nibble = data[*pos] & 0x0f;
            *pos += 1;
        } else {
            nibble = (data[*pos] >> 4) & 0x0f;
        }
        match nibble {
            0..=9 => text.push(char::from(b'0' + nibble)),
            0x0a => text.push('.'),
            0x0b => text.push('e'),
            0x0c => text.push_str("e-"),
            0x0e => text.push('-'),
            0x0d => {}
            0x0f => {
                if position % 2 == 0 && data[*pos] != 0xff {
                    fail = true;
                }
                break;
            }
            _ => fail = true,
        }
        position += 1;
    }
    if fail || nibble != 0x0f {
        return None;
    }
    strtod(&text)
}

/// strtod that must consume the whole string.
fn strtod(text: &str) -> Option<f64> {
    if text.is_empty() {
        return Some(0.0);
    }
    let value: f64 = text.parse().ok()?;
    if value.is_infinite() {
        // ERANGE.
        return None;
    }
    Some(value)
}

impl CffDict {
    pub fn new() -> Self {
        Self::default()
    }

    /// cff_dict_unpack.
    pub fn unpack(data: &[u8]) -> Option<Self> {
        let mut dict = CffDict::new();
        let mut stack: Vec<f64> = Vec::new();
        let mut pos = 0;
        while pos < data.len() {
            let byte = data[pos];
            if byte < 22 {
                dict.add_from_stack(data, &mut pos, &mut stack)?;
            } else if byte == 30 {
                if stack.len() >= CFF_DICT_STACK_LIMIT {
                    return None;
                }
                stack.push(dict_real(data, &mut pos)?);
            } else if byte == 255 || (22..=27).contains(&byte) {
                pos += 1;
            } else {
                if stack.len() >= CFF_DICT_STACK_LIMIT {
                    return None;
                }
                stack.push(dict_integer(data, &mut pos)?);
            }
        }
        // A non-empty stack is "Garbage in CFF DICT data", a warning.
        Some(dict)
    }

    /// add_dict: the operator at `pos` with operands from `stack`.
    fn add_from_stack(&mut self, data: &[u8], pos: &mut usize, stack: &mut Vec<f64>) -> Option<()> {
        let mut id = usize::from(data[*pos]);
        if id == 0x0c {
            *pos += 1;
            if *pos >= data.len() {
                return None;
            }
            id = usize::from(data[*pos]) + CFF_LAST_DICT_OP1;
            if id >= CFF_LAST_DICT_OP {
                return None;
            }
        } else if id >= CFF_LAST_DICT_OP1 {
            return None;
        }
        let (name, argtype) = DICT_OPERATOR[id];
        if name.is_none() {
            // Ignored; the cursor stays on the operator's second byte.
            return Some(());
        }
        if matches!(argtype, CFF_TYPE_NUMBER | CFF_TYPE_BOOLEAN | CFF_TYPE_SID | CFF_TYPE_OFFSET) {
            let value = stack.pop()?;
            self.entries.push(DictEntry { id, values: vec![value] });
        } else if !stack.is_empty() {
            self.entries.push(DictEntry { id, values: std::mem::take(stack) });
        }
        *pos += 1;
        Some(())
    }

    /// cff_dict_pack: ROS first, then the other entries in order.
    pub fn pack(&self, dest: &mut Vec<u8>) -> usize {
        let start = dest.len();
        if let Some(entry) = self.entries.iter().find(|entry| entry.key() == "ROS") {
            put_dict_entry(entry, dest);
        }
        for entry in self.entries.iter().filter(|entry| entry.key() != "ROS") {
            put_dict_entry(entry, dest);
        }
        dest.len() - start
    }

    /// The packed size.
    pub fn packed_len(&self) -> usize {
        self.pack(&mut Vec::new())
    }

    /// cff_dict_add: a zeroed entry unless `key` is there.
    pub fn add(&mut self, key: &str, count: usize) -> Option<()> {
        let id = DICT_OPERATOR.iter().position(|(name, _)| *name == Some(key))?;
        if let Some(entry) = self.entries.iter().find(|entry| entry.id == id) {
            return (entry.values.len() == count).then_some(());
        }
        self.entries.push(DictEntry { id, values: vec![0.0; count] });
        Some(())
    }

    /// cff_dict_remove.
    pub fn remove(&mut self, key: &str) {
        for entry in self.entries.iter_mut().filter(|entry| entry.key() == key) {
            entry.values.clear();
        }
    }

    /// cff_dict_known.
    pub fn known(&self, key: &str) -> bool {
        self.entries.iter().any(|entry| entry.key() == key && !entry.values.is_empty())
    }

    /// cff_dict_get: None where C stops with an error.
    pub fn get(&self, key: &str, idx: usize) -> Option<f64> {
        self.entries.iter().find(|entry| entry.key() == key)?.values.get(idx).copied()
    }

    /// cff_dict_set.
    pub fn set(&mut self, key: &str, idx: usize, value: f64) -> Option<()> {
        *self.entries.iter_mut().find(|entry| entry.key() == key)?.values.get_mut(idx)? = value;
        Some(())
    }

    /// cff_dict_update: SIDs moved into the font's new String INDEX.
    pub fn update(&mut self, cff: &mut CffFont<'_>) -> Option<()> {
        for entry in self.entries.iter_mut().filter(|entry| !entry.values.is_empty()) {
            let argtype = DICT_OPERATOR[entry.id].1;
            let count = if argtype == CFF_TYPE_SID {
                1
            } else if argtype == CFF_TYPE_ROS {
                2
            } else {
                0
            };
            for value in entry.values.iter_mut().take(count) {
                let text = cff.get_string(*value as u16)?;
                *value = f64::from(cff.add_string(&text, true));
            }
        }
        Some(())
    }
}

/// put_dict_entry.
fn put_dict_entry(entry: &DictEntry, dest: &mut Vec<u8>) {
    if entry.values.is_empty() {
        return;
    }
    let argtype = DICT_OPERATOR[entry.id].1;
    let offset = argtype == CFF_TYPE_OFFSET || argtype == CFF_TYPE_SZOFF;
    for &value in &entry.values {
        put_number(value, dest, offset);
    }
    if entry.id < CFF_LAST_DICT_OP1 {
        dest.push(entry.id as u8);
    } else {
        dest.push(12);
        dest.push((entry.id - CFF_LAST_DICT_OP1) as u8);
    }
}

/// cff_dict_put_number.
fn put_number(value: f64, dest: &mut Vec<u8>, offset: bool) {
    let nearint = (value + 0.5).floor();
    if offset {
        let lvalue = value as i32;
        dest.push(29);
        dest.extend(lvalue.to_be_bytes());
    } else if value > f64::from(i32::MAX) || value < f64::from(i32::MIN) || (value - nearint).abs() > 1.0e-5 {
        pack_real(value, dest);
    } else {
        pack_integer(nearint as i32, dest);
    }
}

/// pack_integer.
fn pack_integer(value: i32, dest: &mut Vec<u8>) {
    if (-107..=107).contains(&value) {
        dest.push((value + 139) as u8);
    } else if (108..=1131).contains(&value) {
        let v = 0xf700 + value - 108;
        dest.extend([(v >> 8) as u8, v as u8]);
    } else if (-1131..=-108).contains(&value) {
        let v = 0xfb00 - value - 108;
        dest.extend([(v >> 8) as u8, v as u8]);
    } else if (-32768..=32767).contains(&value) {
        dest.extend([28, (value >> 8) as u8, value as u8]);
    } else {
        dest.push(29);
        dest.extend(value.to_be_bytes());
    }
}

/// pack_real: "%.13g" in nibbles.
fn pack_real(mut value: f64, dest: &mut Vec<u8>) {
    let mut out = vec![30u8];
    if value == 0.0 {
        out.push(0x0f);
        dest.extend(out);
        return;
    }
    let mut pos = 2usize;
    if value < 0.0 {
        out.push(0xe0);
        value *= -1.0;
        pos += 1;
    }
    let text = format_g(value, 13);
    let bytes = text.as_bytes();
    let mut i = 0;
    let put = |out: &mut Vec<u8>, pos: &mut usize, ch: u8| {
        if *pos % 2 == 1 {
            out[*pos / 2] += ch;
        } else {
            if out.len() <= *pos / 2 {
                out.resize(*pos / 2 + 1, 0);
            }
            out[*pos / 2] = ch << 4;
        }
        *pos += 1;
    };
    while i < bytes.len() {
        let ch = match bytes[i] {
            b'.' => 0x0a,
            digit @ b'0'..=b'9' => digit - b'0',
            b'e' => {
                i += 1;
                if bytes.get(i) == Some(&b'-') {
                    0x0c
                } else {
                    0x0b
                }
            }
            // "Invalid character" cannot come from %g of a finite value.
            _ => 0,
        };
        put(&mut out, &mut pos, ch);
        i += 1;
    }
    if pos % 2 == 1 {
        out[pos / 2] += 0x0f;
    } else {
        out.resize(pos / 2 + 1, 0);
        out[pos / 2] = 0xff;
    }
    dest.extend(out);
}

/// printf's "%.<precision>g" for a positive finite value.
pub(crate) fn format_g(value: f64, precision: usize) -> String {
    let p = precision.max(1);
    let sci = format!("{:.*e}", p - 1, value);
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |text: &str| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text.to_string()
        }
    };
    if exponent < -4 || exponent >= p as i32 {
        format!("{}e{}{:02}", trim(mantissa), if exponent < 0 { '-' } else { '+' }, exponent.abs())
    } else {
        trim(&format!("{:.*}", (p as i32 - 1 - exponent) as usize, value))
    }
}

// ---------------------------------------------------------------------
// Charsets and FDSelect

/// cff_charsets: format 0 lists SIDs/CIDs, formats 1 and 2 ranges
/// (first, n_left).
#[derive(Clone, Debug)]
pub(crate) enum Charsets {
    Format0(Vec<u16>),
    Format1(Vec<(u16, u8)>),
    Format2(Vec<(u16, u16)>),
}

impl Charsets {
    /// cff_charsets_lookup_gid: CID (or SID) to GID, 0 if absent.
    pub fn lookup_gid(&self, cid: u16) -> u16 {
        if cid == 0 {
            return 0;
        }
        let cid = u32::from(cid);
        let mut gid = 0u16;
        match self {
            Charsets::Format0(glyphs) => {
                if let Some(i) = glyphs.iter().position(|&glyph| u32::from(glyph) == cid) {
                    return (i + 1) as u16;
                }
            }
            Charsets::Format1(ranges) => {
                for &(first, n_left) in ranges {
                    let (first, n_left) = (u32::from(first), u32::from(n_left));
                    if cid >= first && cid <= first + n_left {
                        return gid.wrapping_add((cid - first + 1) as u16);
                    }
                    gid = gid.wrapping_add((n_left + 1) as u16);
                }
            }
            Charsets::Format2(ranges) => {
                for &(first, n_left) in ranges {
                    let (first, n_left) = (u32::from(first), u32::from(n_left));
                    if cid >= first && cid <= first + n_left {
                        return gid.wrapping_add((cid - first + 1) as u16);
                    }
                    gid = gid.wrapping_add((n_left + 1) as u16);
                }
            }
        }
        0
    }

    /// cff_charsets_lookup_cid: GID (> 0) to CID (or SID); None for an
    /// invalid GID.
    pub fn lookup_cid(&self, gid: u16) -> Option<u16> {
        match self {
            Charsets::Format0(glyphs) => glyphs.get(usize::from(gid).checked_sub(1)?).copied(),
            Charsets::Format1(ranges) => {
                let mut gid = u32::from(gid);
                for &(first, n_left) in ranges {
                    if gid <= u32::from(n_left) + 1 {
                        return Some((gid + u32::from(first)).wrapping_sub(1) as u16);
                    }
                    gid -= u32::from(n_left) + 1;
                }
                None
            }
            Charsets::Format2(ranges) => {
                let mut gid = u32::from(gid);
                for &(first, n_left) in ranges {
                    if gid <= u32::from(n_left) + 1 {
                        return Some((gid + u32::from(first)).wrapping_sub(1) as u16);
                    }
                    gid -= u32::from(n_left) + 1;
                }
                None
            }
        }
    }
}

/// cff_fdselect: format 0 lists FDs, format 3 ranges (first, fd).
#[derive(Clone, Debug)]
pub(crate) enum FdSelect {
    Format0(Vec<u8>),
    Format3(Vec<(u16, u8)>),
}

// ---------------------------------------------------------------------
// The font

/// The bytes of a string made from bytes by char::from.
fn latin1(text: &str) -> Vec<u8> {
    text.chars().map(|c| c as u32 as u8).collect()
}

/// cff_font: one font of a CFF FontSet in `data` at `offset`.
#[derive(Clone, Debug)]
pub(crate) struct CffFont<'a> {
    pub data: &'a [u8],
    pub offset: usize,
    pub index: usize,
    pub major: u8,
    pub minor: u8,
    pub name: CffIndex,
    pub topdict: CffDict,
    pub string: CffIndex,
    /// The String INDEX being built (cff->_string).
    pub new_string: Option<CffIndex>,
    pub gsubr_offset: usize,
    pub gsubr: Option<CffIndex>,
    pub charsets: Option<Charsets>,
    pub fdselect: Option<FdSelect>,
    pub cstrings: Option<CffIndex>,
    pub fdarray: Option<Vec<Option<CffDict>>>,
    pub private: Option<Vec<Option<CffDict>>>,
    pub subrs: Vec<Option<CffIndex>>,
    pub num_glyphs: u16,
    pub num_fds: u8,
    pub flag: u32,
}

impl<'a> CffFont<'a> {
    fn cursor(&self, at: usize) -> Cursor<'a> {
        Cursor { data: self.data, pos: self.offset.saturating_add(at) }
    }

    /// cff_open: Header, Name INDEX, Top DICT INDEX and String INDEX.
    pub fn open(data: &'a [u8], offset: usize, n: usize) -> Option<Self> {
        let mut cursor = Cursor { data, pos: offset };
        let major = cursor.byte()?;
        let minor = cursor.byte()?;
        let hdr_size = cursor.byte()?;
        let offsize = cursor.byte()?;
        if !(1..=4).contains(&offsize) || major > 1 || minor > 0 {
            return None;
        }
        cursor.pos = offset + usize::from(hdr_size);
        let name = get_index(&mut cursor)?;
        if n + 1 > usize::from(name.count) {
            return None;
        }
        let top = get_index(&mut cursor)?;
        if n + 1 > usize::from(top.count) {
            return None;
        }
        let topdict = CffDict::unpack(top.get(n)?)?;
        if topdict.known("CharstringType") && topdict.get("CharstringType", 0)? != 2.0 {
            return None;
        }
        if topdict.known("SyntheticBase") {
            return None;
        }
        let string = get_index(&mut cursor)?;
        let gsubr_offset = cursor.pos - offset;
        let mut cff = CffFont {
            data,
            offset,
            index: n,
            major,
            minor,
            name,
            topdict,
            string,
            new_string: None,
            gsubr_offset,
            gsubr: None,
            charsets: None,
            fdselect: None,
            cstrings: None,
            fdarray: None,
            private: None,
            subrs: Vec::new(),
            num_glyphs: 0,
            num_fds: 0,
            flag: 0,
        };
        let charstrings = cff.topdict.get("CharStrings", 0)? as i32 as usize;
        cff.num_glyphs = cff.cursor(charstrings).pair()?;
        cff.flag |= if cff.topdict.known("ROS") { FONTTYPE_CIDFONT } else { FONTTYPE_FONT };
        if cff.topdict.known("Encoding") {
            match cff.topdict.get("Encoding", 0)? as i32 {
                0 => cff.flag |= ENCODING_STANDARD,
                1 => cff.flag |= ENCODING_EXPERT,
                _ => {}
            }
        } else {
            cff.flag |= ENCODING_STANDARD;
        }
        if cff.topdict.known("charset") {
            match cff.topdict.get("charset", 0)? as i32 {
                0 => cff.flag |= CHARSETS_ISOADOBE,
                1 => cff.flag |= CHARSETS_EXPERT,
                2 => cff.flag |= CHARSETS_EXPSUB,
                _ => {}
            }
        } else {
            cff.flag |= CHARSETS_ISOADOBE;
        }
        Some(cff)
    }

    pub fn is_cid(&self) -> bool {
        self.flag & FONTTYPE_CIDFONT != 0
    }

    /// cff_get_name.
    pub fn get_name(&self) -> Option<String> {
        Some(self.name.get(self.index)?.iter().map(|&byte| char::from(byte)).collect())
    }

    /// cff_set_name: a Name INDEX holding `name`; the bytes it adds.
    pub fn set_name(&mut self, name: &str) -> Option<usize> {
        if name.len() > 127 {
            return None;
        }
        self.name = CffIndex { count: 1, offset: vec![1, name.len() as u32 + 1], data: name.as_bytes().to_vec() };
        Some(5 + name.len())
    }

    /// cff_put_header.
    pub fn put_header(&self, dest: &mut Vec<u8>) -> usize {
        dest.extend([self.major, self.minor, 4, 4]);
        4
    }

    /// cff_get_string.
    pub fn get_string(&self, id: u16) -> Option<String> {
        let id = usize::from(id);
        if id < CFF_STDSTR_MAX {
            return Some(STD_STRINGS[id].to_string());
        }
        let id = id - CFF_STDSTR_MAX;
        if id < usize::from(self.string.count) {
            return Some(self.string.get(id)?.iter().map(|&byte| char::from(byte)).collect());
        }
        None
    }

    /// cff_get_sid: String INDEX first, then the standard strings.
    pub fn get_sid(&self, text: &str) -> Option<u16> {
        let bytes = latin1(text);
        for i in 0..usize::from(self.string.count) {
            if self.string.get(i) == Some(&bytes[..]) {
                return Some((i + CFF_STDSTR_MAX) as u16);
            }
        }
        STD_STRINGS.iter().position(|&s| s == text).map(|i| i as u16)
    }

    /// cff_update_string.
    pub fn update_string(&mut self) {
        self.string = self.new_string.take().unwrap_or_default();
    }

    /// cff_add_string: to the String INDEX being built.
    pub fn add_string(&mut self, text: &str, unique: bool) -> u16 {
        let strings = self.new_string.get_or_insert_with(CffIndex::default);
        let bytes = latin1(text);
        if unique {
            if let Some(i) = STD_STRINGS.iter().position(|&s| s == text) {
                return i as u16;
            }
            for i in 0..usize::from(strings.count) {
                if strings.get(i) == Some(&bytes[..]) {
                    return (i + CFF_STDSTR_MAX) as u16;
                }
            }
        }
        if strings.count == 0 {
            strings.offset = vec![1];
        }
        let offset = *strings.offset.last().unwrap();
        strings.offset.push(offset + bytes.len() as u32);
        strings.data.truncate(offset as usize - 1);
        strings.data.extend_from_slice(&bytes);
        let idx = strings.count;
        strings.count += 1;
        (usize::from(idx) + CFF_STDSTR_MAX) as u16
    }

    /// cff_read_charsets.
    pub fn read_charsets(&mut self) -> Option<()> {
        if !self.topdict.known("charset") {
            self.flag |= CHARSETS_ISOADOBE;
            self.charsets = None;
            return Some(());
        }
        let offset = self.topdict.get("charset", 0)? as i32;
        match offset {
            0 => {
                self.flag |= CHARSETS_ISOADOBE;
                self.charsets = None;
                return Some(());
            }
            1 => {
                self.flag |= CHARSETS_EXPERT;
                self.charsets = None;
                return Some(());
            }
            2 => {
                self.flag |= CHARSETS_EXPSUB;
                self.charsets = None;
                return Some(());
            }
            _ => {}
        }
        let mut cursor = self.cursor(offset as usize);
        let format = cursor.byte()?;
        let mut count = self.num_glyphs.wrapping_sub(1);
        let charsets = match format {
            0 => {
                let n = self.num_glyphs.wrapping_sub(1);
                let mut glyphs = Vec::with_capacity(usize::from(n));
                for _ in 0..n {
                    glyphs.push(cursor.pair()?);
                }
                count = 0;
                Charsets::Format0(glyphs)
            }
            1 => {
                let mut ranges = Vec::new();
                while count > 0 && ranges.len() < usize::from(self.num_glyphs) {
                    let first = cursor.pair()?;
                    let n_left = cursor.byte()?;
                    count = count.wrapping_sub(u16::from(n_left) + 1);
                    ranges.push((first, n_left));
                }
                Charsets::Format1(ranges)
            }
            2 => {
                let mut ranges = Vec::new();
                while count > 0 && ranges.len() < usize::from(self.num_glyphs) {
                    let first = cursor.pair()?;
                    let n_left = cursor.pair()?;
                    count = count.wrapping_sub(n_left.wrapping_add(1));
                    ranges.push((first, n_left));
                }
                Charsets::Format2(ranges)
            }
            _ => return None,
        };
        if count > 0 {
            return None;
        }
        self.charsets = Some(charsets);
        Some(())
    }

    /// cff_charsets_lookup: None where C stops with an error.
    pub fn charsets_lookup(&self, cid: u16) -> Option<u16> {
        if self.flag & HAVE_STANDARD_CHARSETS != 0 {
            return None;
        }
        Some(self.charsets.as_ref()?.lookup_gid(cid))
    }

    /// cff_charsets_lookup_inverse.
    pub fn charsets_lookup_inverse(&self, gid: u16) -> Option<u16> {
        if self.flag & HAVE_STANDARD_CHARSETS != 0 {
            return None;
        }
        let charsets = self.charsets.as_ref()?;
        if gid == 0 {
            return Some(0);
        }
        charsets.lookup_cid(gid)
    }

    /// cff_get_glyphname.
    pub fn glyph_name(&self, gid: u16) -> Option<String> {
        self.get_string(self.charsets_lookup_inverse(gid)?)
    }

    /// cff_pack_charsets.
    pub fn pack_charsets(&self, dest: &mut Vec<u8>) -> usize {
        if self.flag & HAVE_STANDARD_CHARSETS != 0 {
            return 0;
        }
        let Some(charsets) = &self.charsets else { return 0 };
        let start = dest.len();
        match charsets {
            Charsets::Format0(glyphs) => {
                dest.push(0);
                for glyph in glyphs {
                    dest.extend(glyph.to_be_bytes());
                }
            }
            Charsets::Format1(ranges) => {
                dest.push(1);
                for &(first, n_left) in ranges {
                    dest.extend(first.to_be_bytes());
                    dest.push(n_left);
                }
            }
            Charsets::Format2(ranges) => {
                dest.push(2);
                for &(first, n_left) in ranges {
                    dest.extend(first.to_be_bytes());
                    dest.extend(n_left.to_be_bytes());
                }
            }
        }
        dest.len() - start
    }

    /// cff_read_fdselect.
    pub fn read_fdselect(&mut self) -> Option<()> {
        if !self.is_cid() {
            return Some(());
        }
        let offset = self.topdict.get("FDSelect", 0)? as i32;
        let mut cursor = self.cursor(offset as usize);
        let format = cursor.byte()?;
        self.fdselect = Some(match format {
            0 => FdSelect::Format0(cursor.bytes(usize::from(self.num_glyphs))?.to_vec()),
            3 => {
                let n = cursor.pair()?;
                let mut ranges = Vec::with_capacity(usize::from(n));
                for _ in 0..n {
                    let first = cursor.pair()?;
                    let fd = cursor.byte()?;
                    ranges.push((first, fd));
                }
                if ranges.first().map(|range| range.0) != Some(0) {
                    return None;
                }
                if cursor.pair()? != self.num_glyphs {
                    return None;
                }
                FdSelect::Format3(ranges)
            }
            _ => return None,
        });
        Some(())
    }

    /// cff_pack_fdselect.
    pub fn pack_fdselect(&self, dest: &mut Vec<u8>) -> Option<usize> {
        let Some(fdselect) = &self.fdselect else { return Some(0) };
        let start = dest.len();
        match fdselect {
            FdSelect::Format0(fds) => {
                if fds.len() != usize::from(self.num_glyphs) {
                    return None;
                }
                dest.push(0);
                dest.extend_from_slice(fds);
            }
            FdSelect::Format3(ranges) => {
                dest.push(3);
                dest.extend((ranges.len() as u16).to_be_bytes());
                for &(first, fd) in ranges {
                    dest.extend(first.to_be_bytes());
                    dest.push(fd);
                }
                dest.extend(self.num_glyphs.to_be_bytes());
            }
        }
        Some(dest.len() - start)
    }

    /// cff_fdselect_lookup.
    pub fn fdselect_lookup(&self, gid: u16) -> Option<u8> {
        let fdselect = self.fdselect.as_ref()?;
        if gid >= self.num_glyphs {
            return None;
        }
        let fd = match fdselect {
            FdSelect::Format0(fds) => *fds.get(usize::from(gid))?,
            FdSelect::Format3(ranges) => {
                if gid == 0 {
                    ranges.first()?.1
                } else {
                    let mut i = 1;
                    while i < ranges.len() && gid >= ranges[i].0 {
                        i += 1;
                    }
                    ranges[i - 1].1
                }
            }
        };
        (fd < self.num_fds).then_some(fd)
    }

    /// cff_read_fdarray.
    pub fn read_fdarray(&mut self) -> Option<()> {
        if !self.is_cid() {
            return Some(());
        }
        let offset = self.topdict.get("FDArray", 0)? as i32;
        let index = get_index(&mut self.cursor(offset as usize))?;
        self.num_fds = index.count as u8;
        let mut fdarray = Vec::with_capacity(usize::from(index.count));
        for i in 0..usize::from(index.count) {
            let data = index.get(i)?;
            fdarray.push(if data.is_empty() { None } else { Some(CffDict::unpack(data)?) });
        }
        self.fdarray = Some(fdarray);
        Some(())
    }

    /// cff_read_private.
    pub fn read_private(&mut self) -> Option<()> {
        let read = |cff: &Self, dict: &CffDict| -> Option<Option<CffDict>> {
            if dict.known("Private") {
                let size = dict.get("Private", 0)? as i32;
                if size > 0 {
                    let offset = dict.get("Private", 1)? as i32;
                    let data = cff.cursor(offset as usize).bytes(size as usize)?;
                    return Some(Some(CffDict::unpack(data)?));
                }
            }
            Some(None)
        };
        if self.is_cid() {
            if self.fdarray.is_none() {
                self.read_fdarray()?;
            }
            let mut private = Vec::with_capacity(usize::from(self.num_fds));
            for i in 0..usize::from(self.num_fds) {
                private.push(match self.fdarray.as_ref()?.get(i)? {
                    Some(dict) => read(self, dict)?,
                    None => None,
                });
            }
            self.private = Some(private);
        } else {
            self.num_fds = 1;
            let private = read(self, &self.topdict)?;
            self.private = Some(vec![private]);
        }
        Some(())
    }

    /// cff_read_subrs (with the Global Subrs INDEX).
    pub fn read_subrs(&mut self) -> Option<()> {
        if self.is_cid() && self.fdarray.is_none() {
            self.read_fdarray()?;
        }
        if self.private.is_none() {
            self.read_private()?;
        }
        if self.gsubr.is_none() {
            self.gsubr = Some(get_index(&mut self.cursor(self.gsubr_offset))?);
        }
        let mut subrs = Vec::with_capacity(usize::from(self.num_fds));
        for i in 0..usize::from(self.num_fds) {
            let private = self.private.as_ref()?.get(i)?.as_ref();
            subrs.push(match private {
                Some(private) if private.known("Subrs") => {
                    let parent = if self.is_cid() { self.fdarray.as_ref()?.get(i)?.as_ref()? } else { &self.topdict };
                    let offset = parent.get("Private", 1)? as i32 + private.get("Subrs", 0)? as i32;
                    Some(get_index(&mut self.cursor(offset as usize))?)
                }
                _ => None,
            });
        }
        self.subrs = subrs;
        Some(())
    }

    /// The CharStrings INDEX header (cff_get_index_header after seeking to
    /// CharStrings) and the absolute offset of its object data.
    pub fn charstrings_header(&self) -> Option<(CffIndex, usize)> {
        let offset = self.topdict.get("CharStrings", 0)? as i32;
        let mut cursor = self.cursor(offset as usize);
        let index = get_index_header(&mut cursor)?;
        Some((index, cursor.pos))
    }
}
