// SPDX-License-Identifier: GPL-2.0-or-later
//! Every Type 1 font of a folder against pdfTeX, to be repeated for each
//! release and each new TeX Live:
//!
//!     NOVATEX_TYPE1_FONTS=/usr/local/texlive/2026/texmf-dist \
//!         cargo test --release every_type1_font -- --include-ignored --nocapture
//!
//! (More folders: with a colon. About an hour for the 8137 files of TeX Live
//! 2026.) Each file is embedded three ways: a subset by an encoding file of
//! its glyphs, a subset by its own encoding, and whole. The program, the
//! encoding, the widths and the descriptor have to be pdfTeX's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ntpf16_tests::work_dir;
use crate::ntpf_tests::{need, skipped, tfm, Job, Marks, Settings, PT};
use crate::pdf::subset::Program;

/// What differs and may: of its own damaged test font pdfTeX makes no subset.
const KNOWN: [&str; 1] = ["cmr10-corrupt.pfb"];

fn font_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            font_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "pfb" || extension == "pfa") {
            files.push(path);
        }
    }
}

fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?.windows(needle.len()).position(|part| part == needle).map(|at| at + from)
}

/// The numbered objects, from the word after `obj` on.
fn objects(pdf: &[u8]) -> BTreeMap<usize, &[u8]> {
    let mut objects = BTreeMap::new();
    let mut at = 0;
    while let Some(place) = find(pdf, b" 0 obj", at) {
        let digits = pdf[..place].iter().rev().take_while(|byte| byte.is_ascii_digit()).count();
        if let Ok(number) = String::from_utf8_lossy(&pdf[place - digits..place]).parse() {
            objects.entry(number).or_insert(&pdf[place + 6..]);
        }
        at = place + 6;
    }
    objects
}

/// A value of an object's dictionary as text, a reference replaced by its
/// object; white space between words is one space.
fn value(objects: &BTreeMap<usize, &[u8]>, object: &[u8], key: &str) -> Option<String> {
    let end = [&b"endobj"[..], b"stream"].iter().filter_map(|end| find(object, end, 0)).min()?;
    // A name can have any bytes: a character for each, here and below.
    let read = |part: &[u8]| part.iter().map(|&byte| char::from(byte)).collect::<String>();
    let text = read(&object[..end]);
    let is_key = |at: &usize| text[..*at].ends_with('/') && !text[at + key.len()..].starts_with(|c: char| c.is_ascii_alphanumeric());
    let place = text.match_indices(key).map(|(at, _)| at).find(is_key)?;
    let rest = text[place + key.len()..].trim_start();
    let value = match rest.chars().next()? {
        '[' => rest.split(']').next()?[1..].to_owned(),
        '(' => rest.split(')').next()?[1..].to_owned(),
        '/' => rest[1..].split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').next()?.to_owned(),
        _ => rest.split(['/', '>', '\n']).next()?.to_owned(),
    };
    let words: Vec<&str> = value.split_ascii_whitespace().collect();
    if let [number, "0", "R"] = words[..] {
        let object = objects.get(&number.parse().ok()?)?;
        let end = find(object, b"endobj", 0)?;
        return Some(read(&object[..end]).trim().trim_matches(['[', ']']).split_ascii_whitespace().collect::<Vec<_>>().join(" "));
    }
    Some(words.join(" "))
}

/// `[65 /A /B 90 /Z]` by code.
fn differences(text: &str) -> BTreeMap<usize, String> {
    let mut map = BTreeMap::new();
    let mut code = 0;
    for word in text.split("Differences").nth(1).unwrap_or(text).replace(['[', ']'], " ").replace('/', " /").split_ascii_whitespace() {
        if let Some(name) = word.strip_prefix('/') {
            map.insert(code, name.to_owned());
            code += 1;
        } else if let Ok(number) = word.parse() {
            code = number;
        }
    }
    map
}

/// The PDF's one font, part by part.
fn facts(pdf: &[u8]) -> BTreeMap<&'static str, String> {
    let objects = objects(pdf);
    let mut facts = BTreeMap::new();
    for font in objects.values().filter(|object| value(&objects, object, "Type").as_deref() == Some("Font")) {
        for key in ["BaseFont", "FirstChar", "LastChar", "Widths"] {
            // 500.0 is 500.
            let words = value(&objects, font, key).unwrap_or_default();
            facts.insert(key, words.split(' ').map(|word| word.parse::<f64>().map_or(word.to_owned(), |number| number.to_string())).collect::<Vec<_>>().join(" "));
        }
        let encoding = value(&objects, font, "Differences").or_else(|| value(&objects, font, "Encoding").filter(|text| text.contains("Differences")));
        facts.insert("Encoding", format!("{:?}", differences(&encoding.unwrap_or_default())));
    }
    for descriptor in objects.values().filter(|object| value(&objects, object, "Type").as_deref() == Some("FontDescriptor")) {
        for key in ["Flags", "FontBBox", "Ascent", "CapHeight", "Descent", "ItalicAngle", "StemV", "XHeight"] {
            facts.insert(key, value(&objects, descriptor, key).unwrap_or_default());
        }
        let mut names: Vec<String> = value(&objects, descriptor, "CharSet").unwrap_or_default().split('/').map(str::to_owned).collect();
        names.sort();
        names.dedup();
        facts.insert("CharSet", names.join(" "));
    }
    let Some(file) = find(pdf, b"/FontFile ", 0) else { return facts };
    let number: String = pdf[file + 10..].iter().take_while(|byte| byte.is_ascii_digit()).map(|&byte| char::from(byte)).collect();
    let object = objects[&number.parse::<usize>().unwrap()];
    let length = |key: &str| value(&objects, object, key).unwrap().parse::<usize>().unwrap();
    let start = find(object, b"stream\n", 0).unwrap() + 7;
    let mut data = object[start..start + length("Length")].to_vec();
    if value(&objects, object, "Filter").is_some() {
        data = crate::pdf::inflate::inflate_zlib(&data, false, 1 << 30).unwrap();
    }
    let lengths = ["Length1", "Length2", "Length3"].map(length);
    let program = match Program::parse(&[&data[..]], lengths) {
        Some(program) => format!("{:?}", program.glyphs()),
        None => format!("{data:?}"),
    };
    facts.insert("program", program);
    facts
}

/// The glyphs' names and the program's own encoding, read apart from the
/// back end's code for it.
fn names(file: &[u8]) -> Option<(Vec<String>, Vec<u8>)> {
    let data = crate::pdf::regular_program(file.into());
    let part = |at: usize| Some((at + 6, u32::from_le_bytes(data.get(at + 2..at + 6)?.try_into().ok()?) as usize));
    let (first, length1) = part(0)?;
    let (second, length2) = part(first + length1)?;
    let parts = [&data[first..first + length1], &data[second..second + length2]];
    let program = Program::parse(&parts, [length1, length2, 0])?;
    let glyphs: Vec<String> = program.glyphs().into_keys().map(|name| String::from_utf8_lossy(&name).into_owned()).filter(|name| name != ".notdef").collect();
    let clear: String = parts[0].iter().map(|&byte| char::from(byte)).collect();
    let codes = if clear.split_ascii_whitespace().any(|word| word == "StandardEncoding") {
        (0..=255).filter(|&code| crate::pdf::subset::standard_encoding(code).is_some_and(|name| glyphs.iter().any(|glyph| glyph == name))).collect()
    } else if clear.contains("putinterval") {
        // Characters by copies inside the array, and some without a name.
        (0..=255).collect()
    } else {
        let mut codes: Vec<u8> = clear
            .replace('/', " /")
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .windows(4)
            .filter(|words| words[0] == "dup" && words[3] == "put" && words[2].strip_prefix('/').is_some_and(|name| glyphs.iter().any(|glyph| glyph == name)))
            .filter_map(|words| words[1].parse().ok())
            .collect();
        codes.sort_unstable();
        codes.dedup();
        codes
    };
    Some((glyphs, codes))
}

/// Whether a file begins as a Type 1 font does. (cm-unicode's Fontmap.CMU.pfb
/// is a list of fonts for Ghostscript.)
fn is_type1(file: &Path) -> bool {
    let data = std::fs::read(file).unwrap();
    data.starts_with(&[0x80, 1]) || data.starts_with(b"%!")
}

/// Whether a file that is left out is a text with nothing of a Type 1 font.
fn is_other_text(file: &Path) -> bool {
    let data = std::fs::read(file).unwrap();
    let text = data.iter().all(|byte| byte.is_ascii_graphic() || byte.is_ascii_whitespace());
    text && [&b"%!"[..], b"FontName", b"eexec"].iter().all(|mark| find(&data, mark, 0).is_none())
}

fn compare(dir: &Path, file: &Path) -> Vec<String> {
    let data = std::fs::read(file).unwrap();
    let Some((glyphs, codes)) = names(&data) else { return vec!["no glyphs found".to_owned()] };
    let metrics = tfm("ecrm1000", None);
    std::fs::write(dir.join("ecrm.tfm"), need("ecrm1000.tfm")).unwrap();
    std::fs::write(dir.join("f.pfb"), &data).unwrap();
    let encoding = format!("/E [\n/{}\n] def\n", glyphs.iter().cycle().take(256).cloned().collect::<Vec<_>>().join("\n/"));
    std::fs::write(dir.join("e.enc"), &encoding).unwrap();
    let mut found = Vec::new();
    for (kind, codes, encoding, whole) in [
        ("by an encoding file", (0..=255).collect(), Some(&encoding), false),
        ("by its own encoding", codes.clone(), None, false),
        ("whole", codes, None, true),
    ] {
        if glyphs.is_empty() || codes.is_empty() {
            continue;
        }
        let mut job = Job::new(6);
        job.settings(Settings::default()).blob(1, &data).font(1, &metrics, &[0, 1]);
        if let Some(encoding) = encoding {
            job.blob(2, encoding.as_bytes());
        }
        job.type1(1, 1, encoding.map(|_| 2), None, whole, &[0, 0]);
        let mut marks = Marks::default();
        for &code in &codes {
            marks.glyph(0, 10 * PT, 1, code);
        }
        job.page(0, &marks, None).render(0, 0, 1);
        let ours = job.run().pop().unwrap();
        let line = format!("ecrm XXXX {}{}f.pfb", if encoding.is_some() { "<e.enc " } else { "" }, if whole { "<<" } else { "<" });
        let shown: String = codes.iter().map(|code| format!("\\char{code}\\kern0pt ")).collect();
        let text = format!(
            "\\catcode`\\{{=1 \\catcode`\\}}=2 \\pdfoutput=1 \\pdfcompresslevel=0 \\pdfobjcompresslevel=0 \\pdfmapfile{{}}\\pdfmapline{{={line}}}\\font\\x=ecrm \\x \\shipout\\hbox{{{shown}}}\\end\n"
        );
        std::fs::write(dir.join("t.tex"), text).unwrap();
        let _ = std::fs::remove_file(dir.join("t.pdf"));
        let status = std::process::Command::new("pdftex")
            .args(["-ini", "-etex", "-interaction=batchmode", "t.tex"])
            .current_dir(dir)
            .output()
            .unwrap_or_else(|error| panic!("pdftex: {error} (needs TeX Live)"));
        let theirs = std::fs::read(dir.join("t.pdf")).ok().filter(|_| status.status.success());
        match (ours, theirs) {
            (Ok(ours), Some(theirs)) => {
                let (ours, mut theirs) = (facts(&ours), facts(&theirs));
                assert!(theirs.contains_key("program") && theirs.contains_key("Widths"), "{}: pdfTeX's PDF was not understood", file.display());
                for (key, value) in &mut theirs {
                    let ours = ours.get(key).map_or("", String::as_str);
                    if ours != value {
                        let short = |text: &str| text.chars().take(60).collect::<String>();
                        found.push(format!("{kind}: {key} {} instead of {}", short(ours), short(value)));
                    }
                }
            }
            (Err(error), Some(_)) => found.push(format!("{kind}: refused, {error:?}")),
            (Ok(_), None) => found.push(format!("{kind}: pdfTeX refuses it")),
            (Err(_), None) => {}
        }
    }
    found
}

#[test]
#[ignore = "needs TeX Live"]
fn every_type1_font_as_pdftex() {
    let Ok(dirs) = std::env::var("NOVATEX_TYPE1_FONTS") else {
        return skipped("every_type1_font_as_pdftex", "NOVATEX_TYPE1_FONTS is not set");
    };
    let mut files = Vec::new();
    for dir in dirs.split(':') {
        font_files(Path::new(dir), &mut files);
    }
    files.sort();
    let (files, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|file| is_type1(file));
    println!("{} files left out, which are not Type 1 fonts: {others:?}", others.len());
    let doubtful: Vec<_> = others.iter().filter(|file| !is_other_text(file)).collect();
    assert!(doubtful.is_empty(), "not a font's beginning, but no other text: {doubtful:?}");
    assert!(!files.is_empty(), "no font files in {dirs}");
    let next = std::sync::atomic::AtomicUsize::new(0);
    let bad = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for worker in 0..3 {
            let (files, next, bad) = (&files, &next, &bad);
            scope.spawn(move || {
                let dir = work_dir(&format!("type1-{worker}"));
                while let Some(file) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let known = KNOWN.iter().any(|known| file.ends_with(known));
                    for what in compare(&dir, file) {
                        println!("{}: {what}{}", file.display(), if known { " (known)" } else { "" });
                        if !known {
                            bad.lock().unwrap().push(file.display().to_string());
                        }
                    }
                }
                let _ = std::fs::remove_dir_all(dir);
            });
        }
    });
    let mut bad = bad.into_inner().unwrap();
    bad.sort();
    bad.dedup();
    println!("{} files, {} not as pdfTeX", files.len(), bad.len());
    assert!(bad.is_empty(), "{bad:?}");
}
