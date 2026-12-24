// SPDX-License-Identifier: GPL-2.0-or-later
//! Glyph names from a font's `post` table (OpenType specification, post),
//! for the ToUnicode of glyphs no character maps to.

use super::sfnt::{u16_at, u32_at};

/// The names of a `post` table of format 1 or 2; the other formats have
/// none (2.5 is obsolete).
pub(crate) enum GlyphNames<'a> {
    /// Format 1: the glyphs are the standard ones.
    Standard,
    /// Format 2: for each glyph a standard name, or from 258 on one of the
    /// table's own strings.
    Own { indices: &'a [u8], strings: Vec<&'a [u8]> },
}

impl<'a> GlyphNames<'a> {
    pub fn read(post: &'a [u8]) -> Option<Self> {
        match u32_at(post, 0)? {
            0x0001_0000 => Some(Self::Standard),
            0x0002_0000 => {
                let count = usize::from(u16_at(post, 32)?);
                let (indices, mut rest) = post.get(34..)?.split_at_checked(2 * count)?;
                let mut strings = Vec::new();
                // No index reaches further.
                while strings.len() < 65_536 - STANDARD.len() {
                    let Some((&length, after)) = rest.split_first() else { break };
                    // The last one can be cut off.
                    let Some((string, after)) = after.split_at_checked(usize::from(length)) else { break };
                    strings.push(string);
                    rest = after;
                }
                Some(Self::Own { indices, strings })
            }
            _ => None,
        }
    }

    pub fn get(&self, gid: usize) -> Option<&str> {
        match self {
            Self::Standard => STANDARD.get(gid).copied(),
            Self::Own { indices, strings } => {
                let index = usize::from(u16_at(indices, 2 * gid)?);
                match index.checked_sub(STANDARD.len()) {
                    None => Some(STANDARD[index]),
                    Some(own) => std::str::from_utf8(strings.get(own)?).ok(),
                }
            }
        }
    }
}

/// The standard Macintosh glyph order.
const STANDARD: [&str; 258] = [
    ".notdef", ".null", "nonmarkingreturn", "space", "exclam", "quotedbl", "numbersign", "dollar", "percent", "ampersand",
    "quotesingle", "parenleft", "parenright", "asterisk", "plus", "comma", "hyphen", "period", "slash", "zero", "one", "two",
    "three", "four", "five", "six", "seven", "eight", "nine", "colon", "semicolon", "less", "equal", "greater", "question",
    "at", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W",
    "X", "Y", "Z", "bracketleft", "backslash", "bracketright", "asciicircum", "underscore", "grave", "a", "b", "c", "d", "e",
    "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "braceleft",
    "bar", "braceright", "asciitilde", "Adieresis", "Aring", "Ccedilla", "Eacute", "Ntilde", "Odieresis", "Udieresis",
    "aacute", "agrave", "acircumflex", "adieresis", "atilde", "aring", "ccedilla", "eacute", "egrave", "ecircumflex",
    "edieresis", "iacute", "igrave", "icircumflex", "idieresis", "ntilde", "oacute", "ograve", "ocircumflex", "odieresis",
    "otilde", "uacute", "ugrave", "ucircumflex", "udieresis", "dagger", "degree", "cent", "sterling", "section", "bullet",
    "paragraph", "germandbls", "registered", "copyright", "trademark", "acute", "dieresis", "notequal", "AE", "Oslash",
    "infinity", "plusminus", "lessequal", "greaterequal", "yen", "mu", "partialdiff", "summation", "product", "pi",
    "integral", "ordfeminine", "ordmasculine", "Omega", "ae", "oslash", "questiondown", "exclamdown", "logicalnot",
    "radical", "florin", "approxequal", "Delta", "guillemotleft", "guillemotright", "ellipsis", "nonbreakingspace", "Agrave",
    "Atilde", "Otilde", "OE", "oe", "endash", "emdash", "quotedblleft", "quotedblright", "quoteleft", "quoteright", "divide",
    "lozenge", "ydieresis", "Ydieresis", "fraction", "currency", "guilsinglleft", "guilsinglright", "fi", "fl", "daggerdbl",
    "periodcentered", "quotesinglbase", "quotedblbase", "perthousand", "Acircumflex", "Ecircumflex", "Aacute", "Edieresis",
    "Egrave", "Iacute", "Icircumflex", "Idieresis", "Igrave", "Oacute", "Ocircumflex", "apple", "Ograve", "Uacute",
    "Ucircumflex", "Ugrave", "dotlessi", "circumflex", "tilde", "macron", "breve", "dotaccent", "ring", "cedilla",
    "hungarumlaut", "ogonek", "caron", "Lslash", "lslash", "Scaron", "scaron", "Zcaron", "zcaron", "brokenbar", "Eth", "eth",
    "Yacute", "yacute", "Thorn", "thorn", "minus", "multiply", "onesuperior", "twosuperior", "threesuperior", "onehalf",
    "onequarter", "threequarters", "franc", "Gbreve", "gbreve", "Idotaccent", "Scedilla", "scedilla", "Cacute", "cacute",
    "Ccaron", "ccaron", "dcroat",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A table of format 2 with these name indices and strings.
    fn table(indices: &[u16], strings: &[&[u8]]) -> Vec<u8> {
        let mut post = vec![0; 32];
        post[1] = 2;
        post.extend_from_slice(&(indices.len() as u16).to_be_bytes());
        post.extend(indices.iter().flat_map(|index| index.to_be_bytes()));
        for string in strings {
            post.push(string.len() as u8);
            post.extend_from_slice(string);
        }
        post
    }

    #[test]
    fn names_of_format_2() {
        // Out of order, standard names between, one string shared.
        let post = table(&[0, 260, 36, 258, 257, 259, 260, 261, 262, 65535], &[b"one", b"two", b"three", b"", b"\xff"]);
        let names = GlyphNames::read(&post).unwrap();
        let all: Vec<Option<&str>> = (0..11).map(|gid| names.get(gid)).collect();
        let expected = [".notdef", "three", "A", "one", "dcroat", "two", "three", ""].map(Some);
        assert_eq!(all[..8], expected);
        assert_eq!(all[8..], [None; 3]);
        // The standard names, by another reader.
        let post = table(&(0..258).collect::<Vec<u16>>(), &[]);
        let (names, other) = (GlyphNames::read(&post).unwrap(), ttf_parser::post::Table::parse(&post).unwrap());
        for gid in 0..258 {
            assert_eq!(names.get(gid), other.glyph_name(ttf_parser::GlyphId(gid as u16)));
        }
    }

    #[test]
    fn other_formats_and_damaged_tables() {
        let mut post = table(&[258, 259], &[b"one", b"two"]);
        // Cut anywhere: no panic, and no name but the right one.
        for end in 0..post.len() {
            if let Some(names) = GlyphNames::read(&post[..end]) {
                assert!(matches!(names.get(0), None | Some("one")) && matches!(names.get(1), None | Some("two")), "{end}");
                assert_eq!(names.get(0).is_some(), end >= 42);
            }
        }
        // More glyphs than the table has bytes.
        post[32] = 0xFF;
        assert!(GlyphNames::read(&post).is_none());
        for (format, first) in [(0x0001_0000u32, Some(Some("A"))), (0x0002_5000, None), (0x0003_0000, None), (0x0004_0000, None), (7, None)] {
            post[..4].copy_from_slice(&format.to_be_bytes());
            let names = GlyphNames::read(&post);
            assert_eq!(names.as_ref().map(|names| names.get(36)), first);
            assert_eq!(names.and_then(|names| names.get(258).map(str::to_owned)), None);
        }
    }
}
