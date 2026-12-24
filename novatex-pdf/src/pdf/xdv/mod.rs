//! The XeTeX PDF backend: a port of xdvipdfmx (dvipdfm-x) driven by page
//! marks, so XeTeX mode writes the PDF xelatex writes.

#![allow(dead_code)]

pub(crate) mod agl;
pub(crate) mod cff;
pub(crate) mod cs_type2;
pub(crate) mod cidtype0;
pub(crate) mod t1;
pub(crate) mod dev;
pub(crate) mod doc;
pub(crate) mod gen2;
pub(crate) mod obj;
pub(crate) mod pageattr;
pub(crate) mod read;
mod post;
pub(crate) mod sfnt;
pub(crate) mod specials;
pub(crate) mod tounicode;
pub(crate) mod truetype;

/// A set of CIDs (or GIDs), kept as a bitmap like xdvipdfmx's
/// `used_chars` arrays.
#[derive(Clone, Default, PartialEq, Eq, Hash, Debug)]
pub(crate) struct UsedGlyphs {
    bits: Vec<u64>,
    count: usize,
}

impl UsedGlyphs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `cid`; true when it was not there yet.
    pub fn insert(&mut self, cid: u16) -> bool {
        let (word, bit) = (usize::from(cid) / 64, cid % 64);
        if self.bits.len() <= word {
            self.bits.resize(word + 1, 0);
        }
        let fresh = self.bits[word] & (1 << bit) == 0;
        if fresh {
            self.bits[word] |= 1 << bit;
            self.count += 1;
        }
        fresh
    }

    pub fn remove(&mut self, cid: u16) {
        let (word, bit) = (usize::from(cid) / 64, cid % 64);
        if let Some(bits) = self.bits.get_mut(word) {
            if *bits & (1 << bit) != 0 {
                *bits &= !(1 << bit);
                self.count -= 1;
            }
        }
    }

    pub fn contains(&self, cid: u16) -> bool {
        self.bits.get(usize::from(cid) / 64).is_some_and(|bits| bits & (1 << (cid % 64)) != 0)
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The CIDs in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        self.bits.iter().enumerate().flat_map(|(word, &bits)| {
            (0..64u16).filter(move |bit| bits & (1 << bit) != 0).map(move |bit| (word as u16) * 64 + bit)
        })
    }

    pub fn last(&self) -> Option<u16> {
        self.iter().last()
    }

    /// Whether every CID of `other` is here.
    pub fn covers(&self, other: &UsedGlyphs) -> bool {
        other.bits.iter().enumerate().all(|(word, &bits)| self.bits.get(word).copied().unwrap_or(0) & bits == bits)
    }
}

/// An encoding file's vector (/Name [ /g0 /g1 ... ] def).
/// The PostScript name of an encoding file's vector (`/Name [ ... ] def`).
pub(crate) fn enc_name(text: &str) -> String {
    let text: String = text.lines().map(|line| line.split('%').next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    let before = &text[..text.find('[').unwrap_or(0)];
    before.split_whitespace().rev().find_map(|token| token.strip_prefix('/')).unwrap_or("Encoding").to_owned()
}

pub(crate) fn parse_enc(text: &str) -> Option<Vec<Option<String>>> {
    let text: String = text.lines().map(|line| line.split('%').next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    let start = text.find('[')?;
    let end = start + text[start..].find(']')?;
    let names: Vec<Option<String>> = text[start + 1..end]
        .split_whitespace()
        .filter_map(|token| token.strip_prefix('/'))
        .map(|name| (name != ".notdef").then(|| name.to_owned()))
        .collect();
    let mut vector = names;
    vector.resize(256, None);
    Some(vector)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::doc::{Interp, MapRecord, A4};
    use std::path::Path;
    use std::sync::Arc;

    fn kpsewhich(name: &str) -> Option<String> {
        let bin = std::env::var("TEXLIVE_BIN").unwrap_or_else(|_| "/Library/TeX/texbin".into());
        let output = std::process::Command::new(format!("{bin}/kpsewhich")).arg(name).output().ok()?;
        let path = String::from_utf8(output.stdout).ok()?.trim().to_owned();
        (!path.is_empty()).then_some(path)
    }

    fn map_entry(map: &str, tfm: &str) -> Option<MapRecord> {
        let line = map.lines().find(|line| line.split_whitespace().next() == Some(tfm))?;
        let mut pfb = None;
        let mut enc = None;
        let mut extend = 1.0;
        let mut slant = 0.0;
        let words: Vec<&str> = line.split_whitespace().collect();
        for (i, word) in words.iter().enumerate() {
            let word = word.trim_start_matches('"');
            let file = word.trim_start_matches('<').trim_start_matches('[').trim_start_matches('<');
            if file.ends_with(".pfb") || file.ends_with(".pfa") {
                pfb = Some(file.to_owned());
            } else if file.ends_with(".enc") {
                enc = Some(file.to_owned());
            } else if word == "ExtendFont" || word.ends_with("ExtendFont") {
                extend = words.get(i.wrapping_sub(1)).and_then(|w| w.trim_matches('"').parse().ok()).unwrap_or(1.0);
            } else if word == "SlantFont" || word.ends_with("SlantFont") {
                slant = words.get(i.wrapping_sub(1)).and_then(|w| w.trim_matches('"').parse().ok()).unwrap_or(0.0);
            }
        }
        let pfb: Arc<[u8]> = std::fs::read(kpsewhich(&pfb?)?).ok()?.into();
        let (encoding, enc_name) = match enc {
            Some(enc) => {
                let text = std::fs::read_to_string(kpsewhich(&enc)?).ok()?;
                (Some(Arc::new(super::parse_enc(&text)?)), super::enc_name(&text))
            }
            None => (None, String::new()),
        };
        Some(MapRecord { pfb, encoding, enc_name, extend, slant })
    }

    /// The XDV's pages, interpreted (fonts via kpsewhich).
    fn interp_of(xdv: &[u8]) -> Interp {
        let map = std::fs::read_to_string(kpsewhich("pdftex.map").unwrap()).unwrap();
        let tfm = |name: &str, size: i32| {
            let bytes = std::fs::read(kpsewhich(&format!("{name}.tfm"))?).ok()?;
            let font = crate::font::Font::from_tfm(&bytes, crate::font::Size::At(size)).ok()?;
            let mut widths = [0i32; 256];
            for (code, width) in widths.iter_mut().enumerate() {
                *width = font.fix_width(code as u8);
            }
            Some((Arc::new(widths), map_entry(&map, name)))
        };
        let file = |path: &str| std::fs::read(path).ok().map(Arc::from);
        let parsed = super::read::read(xdv, &tfm, &file).unwrap_or_else(|| panic!("unreadable XDV"));
        let mut interp = Interp::new(parsed.num, parsed.den, parsed.mag, A4);
        for ops in &parsed.pages {
            interp.page(ops, &parsed.tfm, &parsed.native, &Default::default());
        }
        interp
    }

    /// Our PDF for an XDV that xelatex wrote, to compare with xdvipdfmx's.
    pub(crate) fn xdv_to_pdf(xdv: &[u8]) -> Vec<u8> {
        let mut interp = interp_of(xdv);
        let count = interp.pages.len();
        let lists: Vec<String> = ["texglyphlist.txt", "pdfglyphlist.txt", "glyphlist.txt"]
            .iter()
            .filter_map(|name| std::fs::read_to_string(kpsewhich(name)?).ok())
            .collect();
        let lists: Vec<&str> = lists.iter().map(String::as_str).collect();
        let agl = super::agl::GlyphList::new(&lists);
        super::doc::write_document(&mut interp, &agl, 0..count, None, None, &[]).unwrap()
    }

    /// Every page's paper, for the paper-size fixtures run through
    /// `xetex -ini -no-pdf`, is the snapshot's (0.01 bp). NOVATEX_PAPER_TESTS:
    /// the fixtures' directory; skipped without it or without xetex.
    #[test]
    fn paper_as_xetex() {
        let Ok(dir) = std::env::var("NOVATEX_PAPER_TESTS") else {
            crate::ntpf_tests::skipped("paper_as_xetex", "NOVATEX_PAPER_TESTS is not set");
            return;
        };
        let dir = Path::new(&dir);
        if !dir.join("fixtures").is_dir() {
            crate::ntpf_tests::skipped("paper_as_xetex", &format!("{} was not found", dir.display()));
            return;
        }
        let work = std::env::temp_dir().join(format!("novatex-paper-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        for job in ["sizes", "first-size", "papersize", "pagesize", "first-pagesize", "mag", "offsets"] {
            if !dir.join("fixtures").join(format!("{job}.tex")).is_file() {
                crate::ntpf_tests::skipped("paper_as_xetex", &format!("there is no {job}.tex"));
                continue;
            }
            let tex = dir.join("fixtures").join(format!("{job}.tex"));
            let run = std::process::Command::new("xetex")
                .args(["-ini", "-no-pdf", "-interaction=batchmode"])
                .arg(&tex)
                .current_dir(&work)
                .output();
            let Ok(xdv) = std::fs::read(work.join(format!("{job}.xdv"))) else {
                crate::ntpf_tests::skipped("paper_as_xetex", &format!("xetex did not run ({:?})", run.err()));
                return;
            };
            let interp = interp_of(&xdv);
            let expected = std::fs::read_to_string(dir.join("expected").join(format!("{job}.paper"))).unwrap();
            let rows: Vec<Vec<&str>> =
                expected.lines().filter(|l| l.starts_with(|c: char| c.is_ascii_digit())).map(|l| l.split('\t').collect()).collect();
            assert_eq!(interp.pages.len(), rows.len(), "{job}");
            for (page, row) in interp.pages.iter().zip(&rows) {
                let (w, h): (f64, f64) = (row[1].parse().unwrap(), row[2].parse().unwrap());
                let [_, _, gw, gh] = page.media_box;
                assert!((gw - w).abs() <= 0.01 && (gh - h).abs() <= 0.01, "{job} page {}: {gw} x {gh}, xetex {w} x {h}", row[0]);
            }
        }
        let _ = std::fs::remove_dir_all(&work);
    }

    /// NOVATEX_XDV_FILES: XDV paths; writes `<name>.novatex.pdf` beside each.
    #[test]
    #[ignore]
    fn xdv_files_to_pdf() {
        let Ok(files) = std::env::var("NOVATEX_XDV_FILES") else {
            return crate::ntpf_tests::skipped("xdv_files_to_pdf", "NOVATEX_XDV_FILES is not set");
        };
        for path in files.split(':') {
            let xdv = std::fs::read(path).unwrap();
            let pdf = xdv_to_pdf(&xdv);
            std::fs::write(Path::new(path).with_extension("novatex.pdf"), pdf).unwrap();
        }
    }
}
