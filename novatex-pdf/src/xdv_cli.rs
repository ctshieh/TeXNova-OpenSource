// SPDX-License-Identifier: GPL-2.0-or-later
//! The command line's XDV input: an XDV file that xelatex (or any engine)
//! wrote, with its TFMs, map lines and font files found by kpsewhich.

use std::sync::Arc;

use crate::pdf::xdv::doc::{Interp, MapRecord, A4};

pub(crate) fn kpsewhich(name: &str) -> Option<String> {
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
            (Some(Arc::new(crate::pdf::xdv::parse_enc(&text)?)), crate::pdf::xdv::enc_name(&text))
        }
        None => (None, String::new()),
    };
    Some(MapRecord { pfb, encoding, enc_name, extend, slant })
}

/// The PDF of an XDV file, as xdvipdfmx writes it.
pub fn xdv_file_to_pdf(xdv: &[u8]) -> Result<Vec<u8>, String> {
    let map = kpsewhich("pdftex.map").and_then(|path| std::fs::read_to_string(path).ok()).ok_or("kpsewhich cannot find pdftex.map")?;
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
    let parsed = crate::pdf::xdv::read::read(xdv, &tfm, &file).ok_or("unreadable XDV")?;
    let mut interp = Interp::new(parsed.num, parsed.den, parsed.mag, A4);
    for ops in &parsed.pages {
        interp.page(ops, &parsed.tfm, &parsed.native, &Default::default());
    }
    let lists: Vec<String> = ["texglyphlist.txt", "pdfglyphlist.txt", "glyphlist.txt"]
        .iter()
        .filter_map(|name| std::fs::read_to_string(kpsewhich(name)?).ok())
        .collect();
    let lists: Vec<&str> = lists.iter().map(String::as_str).collect();
    let agl = crate::pdf::xdv::agl::GlyphList::new(&lists);
    crate::pdf::xdv::doc::write_document(&mut interp, &agl, 0..parsed.pages.len(), None, None, &[]).map_err(|(font, reason)| format!("{font}: {reason}"))
}
