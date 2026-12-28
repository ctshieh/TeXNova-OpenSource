// SPDX-License-Identifier: GPL-2.0-or-later
//! NTPF 1.6. The tests marked "needs TeX Live" run pdfTeX over a small
//! document, build the job its engine would send, and compare the PDFs.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::font::{Font, Size};
use crate::ntpf_tests::{content_streams, font_resource_names, tex_file, whatsit, Job, Marks, Settings, PT, TYPE1_12};
use crate::server::{Server, Step};
use crate::vf::VirtualFont;
use crate::wire::{self, Reader, Writer};

/// A directory of one test's own.
pub(crate) fn work_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("novatex-pdf-16-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(crate) fn run(dir: &PathBuf, program: &str, args: &[&str]) {
    let output = std::process::Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|error| panic!("{program}: {error} (needs TeX Live)"));
    assert!(output.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&output.stdout));
}

const PREAMBLE: &str = "\\catcode`\\{=1 \\catcode`\\}=2 \\catcode`\\#=6 \\pdfoutput=1 \\pdfcompresslevel=0 \\pdfobjcompresslevel=0 \
\\pdfpagewidth=600pt \\pdfpageheight=100pt \\pdfhorigin=0pt \\pdfvorigin=0pt \\topskip=0pt \\hbadness=10000 \\parindent=0pt \
\\pdfadjustspacing=2 \\parfillskip=0pt \\tolerance=10000 \\batchmode\n";

/// The PDF pdfTeX makes of `body`.
fn pdftex(dir: &PathBuf, body: &str) -> String {
    std::fs::write(dir.join("t.tex"), format!("{PREAMBLE}{body}\n\\end\n")).unwrap();
    run(dir, "pdftex", &["-ini", "-etex", "-interaction=batchmode", "t.tex"]);
    String::from_utf8_lossy(&std::fs::read(dir.join("t.pdf")).unwrap()).into_owned()
}

/// Characters mapped through three fonts: A is local, B moves by half an
/// em, C draws two rules, D is another TFM at 12pt, E moves between.
const VFA: &str = "(VTITLE a)(DESIGNSIZE R 10.0)
(FONTDIMEN (SLANT R 0.0) (SPACE R 0.25) (QUAD R 1.0) (XHEIGHT R 0.45))
(MAPFONT D 0 (FONTNAME ptmr8r) (FONTDSIZE R 10.0))
(MAPFONT D 1 (FONTNAME cmr10) (FONTDSIZE R 10.0) (FONTAT R 1.2))
(CHARACTER C A (CHARWD R 0.722) (CHARHT R 0.7) (MAP (SETCHAR C A)))
(CHARACTER C B (CHARWD R 2.0) (CHARHT R 0.7) (MAP (SETCHAR C A) (MOVERIGHT R 0.5) (SETCHAR C B)))
(CHARACTER C C (CHARWD R 2.0) (CHARHT R 0.7) (MAP (PUSH) (MOVEDOWN R 0.1) (SETRULE R 0.2 R 1.0) (POP) (MOVERIGHT R 1.0) (SETRULE R 0.3 R 0.5) (SETCHAR C C)))
(CHARACTER C D (CHARWD R 1.5) (CHARHT R 0.7) (MAP (SELECTFONT D 1) (SETCHAR C D) (SELECTFONT D 0) (SETCHAR C E)))
(CHARACTER C E (CHARWD R 0.7) (CHARHT R 0.7) (MAP (MOVERIGHT R 0.1) (SETCHAR C E) (MOVERIGHT R 0.1) (SETCHAR C F)))
";
/// The same through a virtual font of VFA at 11pt.
const VFB: &str = "(VTITLE b)(DESIGNSIZE R 10.0)
(FONTDIMEN (SLANT R 0.0) (SPACE R 0.25) (QUAD R 1.0) (XHEIGHT R 0.45))
(MAPFONT D 0 (FONTNAME c3vfa) (FONTDSIZE R 10.0) (FONTAT R 1.1))
(CHARACTER C A (CHARWD R 0.8) (CHARHT R 0.7) (MAP (SETCHAR C A)))
(CHARACTER C B (CHARWD R 2.4) (CHARHT R 0.7) (MAP (MOVERIGHT R 0.2) (SETCHAR C B) (SETCHAR C A)))
(CHARACTER C C (CHARWD R 3.8) (CHARHT R 0.7) (MAP (SETCHAR C C) (SETCHAR C D)))
";

fn virtual_fonts(dir: &PathBuf) {
    for (name, text) in [("c3vfa", VFA), ("c3vfb", VFB)] {
        std::fs::write(dir.join(format!("{name}.vpl")), text).unwrap();
        run(dir, "vptovf", &[&format!("{name}.vpl")]);
    }
}

fn file(dir: &PathBuf, name: &str) -> Option<Vec<u8>> {
    std::fs::read(dir.join(name)).ok().or_else(|| tex_file(name))
}

/// Sends fonts as the engine does: a virtual font with its VF and local
/// fonts, any other with its map line's program and encoding.
struct Fonts {
    dir: PathBuf,
    map: String,
    ids: HashMap<(String, i32), u32>,
    names: HashMap<String, u32>,
    metrics: HashMap<u32, Font>,
    next: u32,
}

impl Fonts {
    fn new(dir: PathBuf) -> Self {
        let map = String::from_utf8_lossy(&tex_file("pdftex.map").expect("pdftex.map (needs TeX Live)")).into_owned();
        Self { dir, map, ids: HashMap::new(), names: HashMap::new(), metrics: HashMap::new(), next: 1 }
    }

    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }

    fn add(&mut self, job: &mut Job, name: &str, size: i32) -> u32 {
        if let Some(id) = self.ids.get(&(name.to_owned(), size)) {
            return *id;
        }
        let id = self.id();
        let next = self.names.len() as u32 + 1;
        // One dictionary and name for each TFM, as for outline fonts.
        let resource = *self.names.entry(name.to_owned()).or_insert(next);
        let font = Font::from_tfm(&file(&self.dir, &format!("{name}.tfm")).unwrap(), Size::At(size)).unwrap();
        self.ids.insert((name.to_owned(), size), id);
        job.font(id, &font, &[0, resource]);
        self.metrics.insert(id, font);
        if let Some(bytes) = file(&self.dir, &format!("{name}.vf")) {
            let vf = VirtualFont::from_vf(&bytes).unwrap();
            let blob = self.id();
            job.blob(blob, &bytes);
            let bases: Vec<u32> = (0..vf.fonts().len()).map(|index| self.add(job, &vf.fonts()[index].name, vf.base_size(index, size).unwrap())).collect();
            let mut w = Writer::default();
            w.u32(id).u32(blob).u32(bases.len() as u32);
            for base in bases {
                w.u8(1).u32(base);
            }
            job.send(wire::VF, w);
            return id;
        }
        let line = self.map.lines().find(|line| line.split_whitespace().next() == Some(name)).unwrap_or_else(|| panic!("{name}: no map line")).to_owned();
        let files: Vec<&str> = line.split_whitespace().map(|word| word.trim_start_matches(['<', '['])).collect();
        let program = files.iter().find(|word| word.ends_with(".pfb")).unwrap();
        let encoding = files.iter().find(|word| word.ends_with(".enc"));
        let blob = self.id();
        job.blob(blob, &tex_file(program).unwrap());
        let encoding = encoding.map(|name| {
            let blob = self.id();
            job.blob(blob, &tex_file(name).unwrap());
            blob
        });
        job.type1(id, blob, encoding, Some(name), false, TYPE1_12);
        id
    }

    fn expand(&mut self, job: &mut Job, base: u32, amount: i32) -> u32 {
        let id = self.id();
        send_expand(job, id, base, amount);
        let font = self.metrics[&base].expanded(amount);
        self.metrics.insert(id, font);
        id
    }
}

fn send_expand(job: &mut Job, id: u32, base: u32, amount: i32) {
    let mut w = Writer::default();
    w.u32(id).u32(base).u32(amount as u32);
    job.send(wire::FONT_EXPAND, w);
}

/// PAGE of the preamble's paper.
fn page(job: &mut Job, index: u32, marks: &Marks) {
    let mut w = Writer::default();
    w.u32(index).u32((600 * PT) as u32).u32((100 * PT) as u32);
    w.u8(1).u32((600 * PT) as u32).u32((100 * PT) as u32).u32(0).u32(0).bytes(b"").bytes(b"");
    w.u32(marks.count());
    w.out.extend_from_slice(marks.bytes());
    w.u32(0);
    job.send(wire::PAGE, w);
}

/// Each content stream's operators with all their operands: strings as
/// hex, numbers without trailing zeros, rules as `x y w h re`, fonts named by first use.
fn normal(pdf: &str) -> Vec<Vec<String>> {
    content_streams(pdf).into_iter().filter(|stream| !stream.starts_with("%!")).map(operators).collect()
}

fn operators(stream: &str) -> Vec<String> {
    let bytes = stream.as_bytes();
    let mut words = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => {
                let mut hex = String::from("<");
                i += 1;
                while bytes[i] != b')' {
                    if bytes[i] == b'\\' {
                        i += 1;
                        if let Some(code) = stream.get(i..i + 3).and_then(|code| u8::from_str_radix(code, 8).ok()) {
                            hex.push_str(&format!("{code:02X}"));
                            i += 3;
                            continue;
                        }
                    }
                    hex.push_str(&format!("{:02X}", bytes[i]));
                    i += 1;
                }
                words.push(hex + ">");
                i += 1;
            }
            b'<' => {
                let end = i + stream[i..].find('>').unwrap();
                words.push(stream[i..=end].to_uppercase());
                i = end + 1;
            }
            b'[' | b']' => {
                words.push((bytes[i] as char).to_string());
                i += 1;
            }
            byte if byte.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                i += 1;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'[' | b']' | b'(' | b'<' | b'/') {
                    i += 1;
                }
                words.push(stream[start..i].to_owned());
            }
        }
    }
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let mut operation: Vec<String> = Vec::new();
    for word in words {
        let operator = word.bytes().next().is_some_and(|byte| byte.is_ascii_alphabetic());
        operation.push(match word.strip_prefix("/F") {
            Some(name) => {
                let index = seen.iter().position(|other| other == name).unwrap_or_else(|| {
                    seen.push(name.to_owned());
                    seen.len() - 1
                });
                format!("/f{index}")
            }
            None => word.parse::<f64>().map_or(word.clone(), |number| number.to_string()),
        });
        if operator {
            out.push(std::mem::take(&mut operation).join(" "));
            // pdfTeX sets a rule at the origin of a matrix of its own.
            if let [.., save, matrix, rule, fill, restore] = &out[..] {
                if (save.as_str(), fill.as_str(), restore.as_str()) == ("q", "f", "Q") && matrix.starts_with("1 0 0 1 ") && rule.starts_with("0 0 ") {
                    let rule = format!("{}{}", &matrix[8..matrix.len() - 2], &rule[4..]);
                    out.truncate(out.len() - 5);
                    out.extend([rule, "f".to_owned()]);
                }
            }
        }
    }
    out
}

/// A line of `text` in `font` at 10pt, kept from kerning and stretched to
/// its limit of `amount`: pdfTeX's PDF and the back end's.
fn expanded_line(name: &str, font: &str, text: &str, amount: i32) -> (String, Job) {
    let dir = work_dir(name);
    virtual_fonts(&dir);
    let letters: String = text.chars().map(|c| format!("{c}\\kern0pt")).collect();
    let limit = amount.abs();
    // Much wider or narrower than the line: the font expands to its limit.
    let width = if amount > 0 { 550 } else { 1 };
    let body = format!(
        "\\font\\f={font} at 10pt \\pdffontexpand\\f {limit} {limit} 5 autoexpand \\hyphenpenalty=10000\n\
         \\setbox1\\vbox{{\\hsize={width}pt \\f {letters}\\par}}\\shipout\\vbox{{\\box1}}"
    );
    let want = pdftex(&dir, &body);
    let mut job = Job::new(6);
    job.settings(Settings::default());
    let mut fonts = Fonts::new(dir);
    let base = fonts.add(&mut job, font, 10 * PT);
    let used = if amount == 0 { base } else { fonts.expand(&mut job, base, amount) };
    let mut marks = Marks::default();
    let metrics = &fonts.metrics[&used];
    let height = text.bytes().map(|code| metrics.glyph(code).unwrap().height).max().unwrap();
    marks.text(0, height, used, metrics, text.as_bytes());
    page(&mut job, 0, &marks);
    job.render(0, 0, 1);
    job.record(name);
    (want, job)
}

fn text(pdf: Vec<u8>) -> String {
    String::from_utf8_lossy(&pdf).into_owned()
}

#[test]
#[ignore = "needs TeX Live"]
fn an_expanded_virtual_font_as_pdftex() {
    for (name, font, line, amount) in [
        ("vfa-stretch", "c3vfa", "ABCDEA", 20),
        ("vfa-shrink", "c3vfa", "ABCDEA", -20),
        ("vfb-stretch", "c3vfb", "ABCAB", 20),
        ("vfb-shrink", "c3vfb", "ABCAB", -30),
        ("ptmr7t", "ptmr7t", "Hamburgefonstiv", 20),
        ("ptmr7t-shrink", "ptmr7t", "Hamburgefonstiv", -20),
        ("libertine", "LinLibertineT-tlf-t1", "Hamburgefonstiv", 20),
    ] {
        let (want, job) = expanded_line(name, font, line, amount);
        let got = text(job.pdf());
        assert_eq!(normal(&got), normal(&want), "{name}");
        let matrix = format!("{} 0 0 1 0 ", f64::from(1000 + amount) / 1000.0);
        assert!(normal(&got)[0].iter().any(|op| op.starts_with(&matrix)), "{name}: not expanded by {amount}");
        assert_eq!(font_resource_names(&got).concat().len(), font_resource_names(&want).concat().len(), "{name}");
    }
}

/// Programs whose clear text says `/Encoding StandardEncoding def`, with
/// map lines that name no encoding file: Adobe's names for the codes.
#[test]
#[ignore = "needs TeX Live"]
fn a_program_with_standard_encoding_as_pdftex() {
    let dir = work_dir("standard");
    for (name, line) in [("dingbat", "OBCh"), ("arrow", "AC")] {
        let letters: String = line.chars().map(|c| format!("{c}\\kern0pt")).collect();
        let want = pdftex(&dir, &format!("\\font\\f={name} at 20pt \\setbox1\\hbox{{\\f {letters}}}\\shipout\\box1"));
        for minor in [3, 6] {
            let mut job = Job::new(minor);
            job.settings(Settings::default());
            let mut fonts = Fonts::new(dir.clone());
            let id = fonts.add(&mut job, name, 20 * PT);
            let mut marks = Marks::default();
            let metrics = &fonts.metrics[&id];
            let height = line.bytes().map(|code| metrics.glyph(code).unwrap().height).max().unwrap();
            marks.text(0, height, id, metrics, line.as_bytes());
            page(&mut job, 0, &marks);
            job.render(0, 0, 1);
            job.record(&format!("standard-{name}-{minor}"));
            let got = text(job.pdf());
            assert_eq!(normal(&got), normal(&want), "{name}");
            for code in line.chars() {
                assert!(got.contains("/CharSet (") && got.split("/CharSet (").nth(1).unwrap().split(')').next().unwrap().contains(&format!("/{code}")), "{name}: {code} is not in the subset");
            }
            let (a, b) = (drawn(&dir, "got", &job.pdf()), drawn(&dir, "want", &std::fs::read(dir.join("t.pdf")).unwrap()));
            assert!(a.0.iter().any(|&byte| byte == 0) && a.0 == b.0, "{name}: the pages differ at 600 dpi");
        }
    }
}

/// Code, width, height, left, top and pixels.
pub(crate) type Bitmap = (u8, usize, usize, i32, i32, Vec<bool>);

/// A PK file's characters (pktype.web's format).
fn glyphs_of_pk(pk: &[u8]) -> Vec<Bitmap> {
    struct Nybbles<'a> {
        data: &'a [u8],
        at: usize,
        repeat: usize,
        dynamic: usize,
    }
    impl Nybbles<'_> {
        fn next(&mut self) -> usize {
            let byte = self.data[self.at / 2];
            self.at += 1;
            usize::from(if self.at % 2 == 1 { byte >> 4 } else { byte & 15 })
        }
        fn number(&mut self) -> usize {
            let i = self.next();
            match i {
                0 => {
                    let (mut zeros, mut value) = (1, self.next());
                    while value == 0 {
                        zeros += 1;
                        value = self.next();
                    }
                    for _ in 0..zeros {
                        value = value * 16 + self.next();
                    }
                    value - 15 + (13 - self.dynamic) * 16 + self.dynamic
                }
                _ if i <= self.dynamic => i,
                1..=13 => (i - self.dynamic - 1) * 16 + self.next() + self.dynamic + 1,
                14 => {
                    self.repeat = self.number();
                    self.number()
                }
                _ => {
                    self.repeat = 1;
                    self.number()
                }
            }
        }
    }
    let signed = |bytes: &[u8]| bytes[1..].iter().fold(i32::from(bytes[0] as i8), |value, byte| value << 8 | i32::from(*byte));
    let unsigned = |bytes: &[u8]| bytes.iter().fold(0usize, |value, byte| value << 8 | usize::from(*byte));
    assert_eq!(&pk[..2], &[247, 89]);
    let mut at = 3 + usize::from(pk[2]) + 16;
    let mut glyphs = Vec::new();
    loop {
        let flag = pk[at];
        match flag {
            240..=243 => at += 2 + usize::from(flag - 240) + unsigned(&pk[at + 1..at + 2 + usize::from(flag - 240)]),
            244 => at += 5,
            245 => break,
            246 => at += 1,
            _ => {
                let flag = usize::from(flag);
                // Sizes: packet length; then tfm, dx, dy, w, h, hoff, voff.
                let (length, code, fields) = match flag & 7 {
                    7 => (unsigned(&pk[at + 1..at + 5]), unsigned(&pk[at + 5..at + 9]), (at + 9, [4, 4, 4, 4, 4, 4, 4])),
                    big @ 4..=6 => ((big - 4) << 16 | unsigned(&pk[at + 1..at + 3]), usize::from(pk[at + 3]), (at + 4, [3, 2, 0, 2, 2, 2, 2])),
                    small => (small << 8 | usize::from(pk[at + 1]), usize::from(pk[at + 2]), (at + 3, [3, 1, 0, 1, 1, 1, 1])),
                };
                let start = if flag & 7 == 7 { at + 9 } else if flag & 7 >= 4 { at + 4 } else { at + 3 };
                let (mut field, sizes) = fields;
                let mut values = [0i32; 7];
                for (index, size) in sizes.into_iter().enumerate() {
                    if size > 0 {
                        values[index] = if matches!(index, 3 | 4) { unsigned(&pk[field..field + size]) as i32 } else { signed(&pk[field..field + size]) };
                    }
                    field += size;
                }
                let [_, _, _, width, height, hoff, voff] = values;
                let (w, h) = (width as usize, height as usize);
                let mut pixels = Vec::with_capacity(w * h);
                if flag >> 4 == 14 {
                    pixels.extend((0..w * h).map(|bit| pk[field + bit / 8] >> (7 - bit % 8) & 1 == 1));
                } else if w > 0 {
                    let mut r = Nybbles { data: &pk[field..], at: 0, repeat: 0, dynamic: flag >> 4 };
                    let mut black = flag & 8 != 0;
                    let mut row = Vec::new();
                    while pixels.len() < w * h {
                        let mut run = r.number();
                        while run > 0 {
                            let part = run.min(w - row.len());
                            row.resize(row.len() + part, black);
                            run -= part;
                            if row.len() == w {
                                for _ in 0..=std::mem::take(&mut r.repeat) {
                                    pixels.extend_from_slice(&row);
                                }
                                row.clear();
                            }
                        }
                        black = !black;
                    }
                }
                glyphs.push((code as u8, w, h, -hoff, voff, pixels));
                at = start + length;
            }
        }
    }
    glyphs
}

/// BITMAP_FONT's blob.
pub(crate) fn bitmap_blob(glyphs: &[Bitmap]) -> Vec<u8> {
    let mut w = Writer::default();
    w.u32(glyphs.len() as u32);
    for (code, width, height, left, top, pixels) in glyphs {
        w.u8(*code).u32(*width as u32).u32(*height as u32).u32(*left as u32).u32(*top as u32);
        for row in pixels.chunks(*width.max(&1)) {
            for bits in row.chunks(8) {
                w.u8(bits.iter().enumerate().fold(0, |byte, (index, on)| byte | u8::from(*on) << (7 - index)));
            }
        }
    }
    w.out
}

pub(crate) fn send_bitmaps(job: &mut Job, font: u32, dpi: u32, blob: u32) {
    let mut w = Writer::default();
    w.u32(font).u32(dpi).u32(blob);
    job.send(wire::BITMAP_FONT, w);
}

/// The PK file pdfTeX uses for `name` at `size`, made when needed.
fn pk_file(name: &str, font: &Font) -> Vec<u8> {
    let dpi = (600.0 * f64::from(font.size) / f64::from(font.design_size)).round() as i32;
    let mag = format!("{}+{}/600", dpi / 600, dpi % 600);
    let output = std::process::Command::new("mktexpk").current_dir(std::env::temp_dir()).args(["--mfmode", "/", "--bdpi", "600", "--mag", &mag, "--dpi", &dpi.to_string(), name]).output().unwrap();
    let path = String::from_utf8(output.stdout).unwrap();
    std::fs::read(path.trim()).unwrap_or_else(|error| panic!("{name} at {dpi} dpi: {error}"))
}

/// Every font of the pages' resources as text: names of fonts and object
/// numbers left out, streams decoded, keys in order, numbers plain.
fn font_dictionaries(pdf: &[u8]) -> Vec<String> {
    use crate::pdf::reader::{decode_stream, Obj, PdfFile};
    fn show(file: &PdfFile, object: &Obj, out: &mut String) {
        match file.resolve(object).unwrap() {
            Obj::Array(items) => {
                out.push('[');
                for item in items.iter() {
                    show(file, item, out);
                    out.push(' ');
                }
                out.push(']');
            }
            object @ (Obj::Dict(_) | Obj::Stream(..)) => {
                if let Obj::Stream(dict, raw) = &object {
                    let data = decode_stream(dict, &raw.data().unwrap(), Some(file)).unwrap();
                    // An empty glyph's box: pdfTeX writes any.
                    let has_image = data.windows(4).any(|part| part == b"\nBI\n");
                    let text = data.iter().map(|&byte| if byte.is_ascii_graphic() || byte == b' ' { (byte as char).to_string() } else { format!("\\{byte:02x}") }).collect::<String>();
                    out.push_str(if has_image { text.trim_end_matches("\\0a") } else { text.split(' ').next().unwrap() });
                    return;
                }
                let mut entries: Vec<_> = object.dict().unwrap().0.iter().filter(|(key, _)| key.as_ref() != b"Name").collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                out.push_str("<<");
                for (key, value) in entries {
                    out.push_str(&format!("/{} ", String::from_utf8_lossy(key)));
                    show(file, value, out);
                    out.push('\n');
                }
                out.push_str(">>");
            }
            Obj::Name(name) => out.push_str(&format!("/{}", String::from_utf8_lossy(&name))),
            other => match other.number() {
                Some(number) => out.push_str(&number.to_string()),
                None => out.push_str(&format!("{other:?}")),
            },
        }
    }
    let file = PdfFile::parse(pdf.into()).unwrap();
    let mut all = std::collections::BTreeSet::new();
    for page in file.pages().unwrap().iter() {
        let resources = file.resolve(page.resources.as_ref().unwrap()).unwrap();
        let fonts = file.resolve(resources.dict().unwrap().get(b"Font").unwrap()).unwrap();
        for (_, font) in &fonts.dict().unwrap().0 {
            let mut text = String::new();
            show(&file, font, &mut text);
            all.insert(text);
        }
    }
    all.into_iter().collect()
}

/// The page as poppler draws it at 600 dpi, and its text.
pub(crate) fn drawn(dir: &PathBuf, name: &str, pdf: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let file = format!("{name}.pdf");
    std::fs::write(dir.join(&file), pdf).unwrap();
    let poppler = |program: &str, args: &[&str]| {
        std::process::Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|error| panic!("{program}: {error} (needs poppler)")).stdout
    };
    (poppler("pdftoppm", &["-r", "600", "-gray", &file]), poppler("pdftotext", &["-raw", &file, "-"]))
}

const BITMAP_LINES: &[(&str, f64, &str)] = &[
    ("bbm10", 10.0, "1RN"),
    ("bbm10", 12.0, "1ANZ"),
    ("bbm12", 14.4, "1ANZ"),
    ("bbm10", 5.0, "k1"),
    ("bbm17", 24.88, "Rx"),
    ("ccr10", 10.95, "Text"),
    ("skull", 10.0, "A"),
    ("ifsym10", 10.0, "0DHb"),
    ("ccsl10", 20.0, "BCh"),
    ("skull", 40.0, "A"),
    ("matha10", 10.0, "ABa"),
    ("mathb10", 12.0, "ABa"),
    ("mathx10", 10.0, "AB a"),
];

/// Each of BITMAP_LINES on a baseline of its own, as TeX's boxes and marks.
fn bitmap_document(job: &mut Job) -> (String, Marks) {
    let mut tex = String::new();
    let mut lines = String::new();
    let mut marks = Marks::default();
    for (index, (name, points, line)) in BITMAP_LINES.iter().enumerate() {
        let id = index as u32 + 1;
        let size = (points * f64::from(PT)).round() as i32;
        let font = Font::from_tfm(&tex_file(&format!("{name}.tfm")).unwrap(), Size::At(size)).unwrap();
        job.font(id, &font, &[0, id]);
        job.blob(100 + id, &bitmap_blob(&glyphs_of_pk(&pk_file(name, &font))));
        send_bitmaps(job, id, 600, 100 + id);
        let command = (b'a' + index as u8) as char;
        tex.push_str(&format!("\\font\\f{command}={name} at {size}sp "));
        let set: String = line.chars().map(|c| format!("\\char{}\\kern0pt", c as u32)).collect();
        let top = 30 * (index as i32 + 1);
        // Side by side below the large sizes, so all fit the page.
        lines.push_str(&format!("\\hbox to0pt{{\\raise-{top}pt\\hbox{{\\f{command} {set}}}\\hss}}"));
        marks.text(0, top * PT, id, &font, line.as_bytes());
    }
    // The page's reference point is TeX's (0, 0): the box has no height.
    let body = format!("{tex}\\setbox1\\hbox{{{lines}}}\\ht1=0pt \\shipout\\box1");
    (body, marks)
}

fn same_fonts(got: &[String], want: &[String]) {
    for (got, want) in got.iter().zip(want) {
        if let Some(at) = got.bytes().zip(want.bytes()).position(|(a, b)| a != b) {
            let part = |text: &str| text[at.saturating_sub(100)..(at + 200).min(text.len())].to_owned();
            panic!("at {at}\n got {}\nwant {}", part(got), part(want));
        }
        assert_eq!(got.len(), want.len());
    }
}

/// A character the TFM has and the bitmaps lack. pdfTeX writes no glyph
/// and /Widths 0 for it, so a viewer sets the next one too far left; here
/// it is an empty glyph of the font's width. The others are pdfTeX's.
#[test]
#[ignore = "needs TeX Live"]
fn a_character_without_a_bitmap() {
    let font = Font::from_tfm(&tex_file("bbm10.tfm").unwrap(), Size::Design).unwrap();
    let all = glyphs_of_pk(&pk_file("bbm10", &font));
    let some: Vec<Bitmap> = all.iter().filter(|glyph| glyph.0 != b'N').cloned().collect();
    let dictionaries = |glyphs: &[Bitmap], xetex: bool| {
        let mut job = Job::new(6);
        job.settings(Settings::default());
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = u8::from(xetex);
        job.font(1, &font, &[0, 1]).blob(2, &bitmap_blob(glyphs));
        send_bitmaps(&mut job, 1, 600, 2);
        let mut marks = Marks::default();
        marks.text(0, 50 * PT, 1, &font, b"1NR");
        page(&mut job, 0, &marks);
        job.render(0, 0, 1);
        font_dictionaries(&job.pdf()).concat()
    };
    for (xetex, empty) in [(false, "/a78 70.83"), (true, "/x4E 70.8")] {
        let (whole, lacking) = (dictionaries(&all, xetex), dictionaries(&some, xetex));
        let entry = |text: &str, name: &str| text.split('\n').find(|line| line.trim_start_matches('<').contains(name)).unwrap().trim_start_matches("<</CharProcs ").to_owned();
        for name in if xetex { ["/x31", "/x52"] } else { ["/a49", "/a82"] } {
            assert_eq!(entry(&whole, name), entry(&lacking, name));
        }
        assert_eq!(entry(&lacking, empty).trim_start_matches('<'), empty);
        assert_eq!(whole.split("/Widths").nth(1), lacking.split("/Widths").nth(1));
        assert_eq!(whole.split("/Encoding").nth(1), lacking.split("/Encoding").nth(1));
    }
}

#[test]
#[ignore = "needs TeX Live"]
fn bitmap_fonts_as_pdftex() {
    let dir = work_dir("bitmap");
    let mut job = Job::new(6);
    job.settings(Settings { gen_to_unicode: true, ..Settings::default() });
    let (body, marks) = bitmap_document(&mut job);
    pdftex(&dir, &format!("\\pdfpkresolution=600 \\pdfgentounicode=1 \\pdfpageheight=400pt \\pdfmapfile{{}}{body}"));
    let want = std::fs::read(dir.join("t.pdf")).unwrap();
    let mut w = Writer::default();
    w.u32(0).u32((600 * PT) as u32).u32((400 * PT) as u32);
    w.u8(1).u32((600 * PT) as u32).u32((400 * PT) as u32).u32(0).u32(0).bytes(b"").bytes(b"");
    w.u32(marks.count()).out.extend_from_slice(marks.bytes());
    w.u32(0);
    job.send(wire::PAGE, w);
    job.render(0, 0, 1);
    job.record("bitmap");
    let got = job.pdf();
    let (a, b) = (font_dictionaries(&got), font_dictionaries(&want));
    assert_eq!(a.len(), BITMAP_LINES.len());
    same_fonts(&a, &b);
    assert_eq!(a.len(), b.len());
    assert_eq!(normal(&text(got.clone())), normal(&text(want.clone())));
    let (a, b) = (drawn(&dir, "got", &got), drawn(&dir, "want", &want));
    assert!(a.0.len() > 1_000_000 && a.0.iter().any(|&byte| byte == 0), "nothing drawn");
    assert!(a.0 == b.0, "the pages differ at 600 dpi");
    assert_eq!(a.1, b.1);
}

#[test]
#[ignore = "needs TeX Live"]
fn bitmap_fonts_as_the_xdv_driver_writes_them() {
    let dir = work_dir("bitmap-xe");
    let mut job = Job::new(6);
    job.settings(Settings::default());
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
    job.messages[at].1[0] = 1;
    let (body, marks) = bitmap_document(&mut job);
    std::fs::write(dir.join("t.tex"), format!("\\catcode`\\{{=1 \\catcode`\\}}=2 \\batchmode {body}\\end\n")).unwrap();
    run(&dir, "xetex", &["-ini", "-etex", "-no-pdf", "-interaction=batchmode", "t.tex"]);
    // Without the map files and programs: mathabx has Type 1 programs too.
    run(&dir, "sh", &["-c", "TEXFONTMAPS=. T1FONTS=. xdvipdfmx -q -o t.pdf t.xdv"]);
    let want = std::fs::read(dir.join("t.pdf")).unwrap();
    let mut w = Writer::default();
    w.u32(0).u32(0).u32(0).u8(0);
    w.u32(marks.count()).out.extend_from_slice(marks.bytes());
    w.u32(0);
    job.send(wire::PAGE, w);
    job.render(0, 0, 1);
    job.record("bitmap-xe");
    let got = job.pdf();
    let (a, b) = (font_dictionaries(&got), font_dictionaries(&want));
    assert_eq!(a.len(), BITMAP_LINES.len());
    same_fonts(&a, &b);
    assert_eq!(a.len(), b.len());
    let (a, b) = (drawn(&dir, "got", &got), drawn(&dir, "want", &want));
    assert!(a.0.len() > 1_000_000 && a.0.iter().any(|&byte| byte == 0), "nothing drawn");
    assert!(a.0 == b.0, "the pages differ at 600 dpi");
    assert_eq!(a.1, b.1);
}

// Without TeX Live: fonts and virtual fonts made here.

/// A font of 256 characters 5pt wide at 10pt.
pub(crate) fn plain_font(width: i32) -> Font {
    let glyph = crate::font::Dimensions { width, height: 7 * PT, depth: 0 };
    Font::from_parts([0; 4], 10 * PT, 10 * PT, [Some(glyph); 256], vec![0; 7], [0; 256], [(0, 0); 256], Vec::new(), [width / 10 * 16; 256])
}

/// A VF of local fonts 0..`fonts` at the virtual font's size, with the
/// packets given by character.
fn vf_bytes(fonts: u32, packets: &[(u8, &[u8])]) -> Vec<u8> {
    let mut out = vec![247, 202, 0, 0, 0, 0, 0];
    out.extend_from_slice(&(10i32 << 20).to_be_bytes());
    for number in 0..fonts {
        out.extend_from_slice(&[243, number as u8, 0, 0, 0, 0]);
        out.extend_from_slice(&(1i32 << 20).to_be_bytes());
        out.extend_from_slice(&(10i32 << 20).to_be_bytes());
        out.extend_from_slice(&[0, 1, b'x']);
    }
    for (code, packet) in packets {
        out.push(242);
        out.extend_from_slice(&(packet.len() as u32).to_be_bytes());
        out.extend_from_slice(&u32::from(*code).to_be_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(packet);
    }
    out.push(248);
    out
}

fn send_vf(job: &mut Job, font: u32, blob: u32, bytes: &[u8], bases: &[Option<u32>]) {
    job.blob(blob, bytes);
    let mut w = Writer::default();
    w.u32(font).u32(blob).u32(bases.len() as u32);
    for base in bases {
        match base {
            Some(id) => w.u8(1).u32(*id),
            None => w.u8(0),
        };
    }
    job.send(wire::VF, w);
}

/// TYPE1_NAMED: no program, so no font file is needed.
fn send_named(job: &mut Job, font: u32, encoding: u32) {
    let mut w = Writer::default();
    w.u32(font).bytes(b"Plain").u8(0).u8(1).u32(encoding).u8(0).u8(0);
    job.send(wire::TYPE1_NAMED, w);
}

/// `right3` by half an em of a 10pt font, as a fix_word.
const HALF_EM: [u8; 4] = [145, 8, 0, 0];

/// FONT 1 real, 2 virtual over 1 (`A` is A, a move of half an em, B), 3 is
/// 2 expanded by `amount`; `marks` go on page 0.
fn vf_job(minor: u16, amount: i32, marks: &Marks) -> Job {
    let mut job = Job::new(minor);
    job.settings(Settings::default());
    let names: String = (0..256).map(|code| format!("/g{code}")).collect();
    job.blob(9, format!("/E [{names}] def").as_bytes());
    job.font(1, &plain_font(5 * PT), &[0, 1]).font(2, &plain_font(15 * PT), &[0, 2]);
    send_named(&mut job, 1, 9);
    let packet = [&[b'A'][..], &HALF_EM, &[b'B']].concat();
    send_vf(&mut job, 2, 10, &vf_bytes(1, &[(b'A', &packet)]), &[Some(1)]);
    if amount != 0 {
        send_expand(&mut job, 3, 2, amount);
    }
    page(&mut job, 0, marks);
    job
}

fn one_glyph(font: u32) -> Marks {
    let mut marks = Marks::default();
    marks.glyph(0, 10 * PT, font, b'A');
    marks
}

pub(crate) fn error(job: &Job) -> (u8, String) {
    match job.run().pop().expect("no reply") {
        Err((code, fields)) => (code, fields.concat()),
        Ok(_) => panic!("a PDF"),
    }
}

#[test]
fn moves_of_an_expanded_packet_keep_their_size() {
    let mut job = vf_job(6, 100, &one_glyph(3));
    job.render(0, 0, 1);
    let got = normal(&text(job.pdf()));
    // The move of 5pt is 500/1.1 thousandths in the scaled text matrix.
    assert!(got[0].contains(&"1.1 0 0 1 0 89.664 Tm".to_owned()), "{got:?}");
    assert!(got[0].contains(&"[ <41> -455 <42> ] TJ".to_owned()), "{got:?}");
    // Mode 1 sets it too.
    let mut job = vf_job(6, 100, &one_glyph(3));
    job.render(1, 0, 1);
    assert!(normal(&text(job.pdf()))[0].contains(&"[ <41> -455 <42> ] TJ".to_owned()));
}

#[test]
fn an_expanded_virtual_font_needs_1_6() {
    let mut job = vf_job(5, 100, &one_glyph(3));
    job.render(0, 0, 1);
    let (code, message) = error(&job);
    assert_eq!(code, 10);
    assert!(message.contains("an expanded virtual font"), "{message}");
}

#[test]
fn a_virtual_font_in_a_form_is_set() {
    for (font, amount) in [(2, 0), (3, 100)] {
        let mut outer = Marks::default();
        outer.form(0, 20 * PT, 1, &one_glyph(font)).form(100 * PT, 20 * PT, 1, &one_glyph(font));
        let mut job = vf_job(6, amount, &outer);
        let mut w = Writer::default();
        w.u32(1).u8(4).u32(0).bytes(b"").bytes(b"").u32(1).u32((30 * PT) as u32).u32((10 * PT) as u32).u32(0).u32(0).u8(0);
        let inner = one_glyph(font);
        w.u32(inner.count()).out.extend_from_slice(inner.bytes());
        job.send(wire::OBJECT, w);
        job.render(0, 0, 1);
        let got = normal(&text(job.pdf()));
        assert!(got.concat().iter().any(|op| op.starts_with("[ <41> -") && op.ends_with("<42> ] TJ")), "{got:?}");
    }
}

/// Fonts 2 and 4 name each other: decoding ends, drawing is ERROR 10.
#[test]
fn virtual_fonts_that_name_each_other() {
    let mut job = vf_job(6, 20, &one_glyph(3));
    job.font(4, &plain_font(5 * PT), &[0, 4]);
    send_vf(&mut job, 4, 11, &vf_bytes(1, &[(b'A', b"A")]), &[Some(2)]);
    job.messages.retain(|(kind, payload)| !(*kind == wire::VF && payload[0] == 2));
    send_vf(&mut job, 2, 12, &vf_bytes(1, &[(b'A', b"A")]), &[Some(4)]);
    job.render(0, 0, 1);
    let (code, message) = error(&job);
    assert_eq!(code, 10, "{message}");
    assert!(message.contains("nest too deeply"), "{message}");
}

/// Ten levels of 200 characters each would set 200^10 glyphs.
#[test]
fn packets_that_multiply_are_refused() {
    let mut job = vf_job(6, 20, &one_glyph(3));
    job.messages.retain(|(kind, _)| *kind != wire::VF);
    let wide = vf_bytes(1, &[(b'A', &[b'A'; 200])]);
    send_vf(&mut job, 2, 20, &wide, &[Some(11)]);
    for id in 11..18 {
        job.font(id, &plain_font(5 * PT), &[0, id]);
        send_vf(&mut job, id, 20 + id, &wide, &[Some(if id == 17 { 1 } else { id + 1 })]);
    }
    job.render(0, 0, 1);
    let (code, message) = error(&job);
    assert_eq!(code, 10, "{message}");
    assert!(message.contains("draw too much"), "{message}");
}

#[test]
fn forms_nest_only_so_deep() {
    // Inline marks, and OBJECT 4s that show the one before.
    let nested = |depth: usize| {
        let mut marks = Marks::default();
        for _ in 0..depth {
            let mut outer = Marks::default();
            outer.form(0, 0, 1, &marks);
            marks = outer;
        }
        marks
    };
    for (depth, refused) in [(100, false), (129, true), (3000, true)] {
        let mut job = vf_job(6, 0, &nested(depth));
        job.render(0, 0, 1);
        match job.run().pop().unwrap() {
            Err((code, fields)) => assert!(refused == fields.concat().contains("nest more than") && code == 14, "{depth}: {fields:?}"),
            Ok(_) => assert!(!refused, "{depth}"),
        }
    }
}

/// A resident back end's PDF does not depend on the jobs before it.
#[test]
fn a_job_after_another_equals_the_job_alone() {
    let (mut first, mut second) = (vf_job(6, -50, &one_glyph(3)), vf_job(6, 100, &one_glyph(3)));
    first.render(0, 0, 1);
    second.render(0, 0, 1);
    let alone = second.pdf();
    first.messages.extend(second.messages.into_iter().skip(1));
    let replies = first.run();
    assert_eq!(replies.len(), 2);
    assert!(replies[1].as_ref().unwrap() == &alone);
}

/// Changes one byte, cuts or lengthens one message, many times over: every
/// RENDER ends in a PDF or an ERROR, never in a panic.
pub(crate) fn fuzz(job: &Job, rounds: usize) {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below.max(1) as u64) as usize
    };
    for round in 0..rounds {
        let mut messages = job.messages.clone();
        for _ in 0..1 + random(3) {
            // Not HELLO: the job stays a 1.6 job.
            let index = 1 + random(messages.len() - 1);
            let payload = &mut messages[index].1;
            match random(6) {
                0 => payload.truncate(random(payload.len() + 1)),
                1 => payload.extend_from_slice(&[0xFF; 5][..1 + random(5)]),
                2 | 3 if !payload.is_empty() => {
                    let at = random(payload.len());
                    payload[at] ^= 1 << random(8);
                }
                _ if payload.len() >= 4 => {
                    let at = random(payload.len() - 3);
                    let value = [0u32, 1, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF, 0x0010_0000, 0x0100_0000][random(7)];
                    payload[at..at + 4].copy_from_slice(&value.to_le_bytes());
                }
                _ => {}
            }
        }
        let changed = Job { messages };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| changed.run()));
        if let Err(panic) = result {
            let message = panic.downcast_ref::<&str>().map(|text| (*text).to_owned()).or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_default();
            panic!("round {round} panicked: {message}");
        }
    }
}

#[test]
fn malformed_virtual_font_jobs_are_errors() {
    let mut outer = one_glyph(3);
    outer.glyph(50 * PT, 10 * PT, 2, b'A').form(0, 20 * PT, 1, &one_glyph(3));
    let mut job = vf_job(6, 20, &outer);
    job.render(0, 0, 1);
    fuzz(&job, 3000);
}

/// A: 10 by 2, all ink but the last pixel; B: empty; C: one pixel left of
/// and below the reference point.
fn small_bitmaps() -> Vec<u8> {
    let mut ink = vec![true; 20];
    ink[19] = false;
    bitmap_blob(&[(b'A', 10, 2, 1, 1, ink), (b'B', 0, 0, 0, 0, Vec::new()), (b'C', 1, 1, -3, -4, vec![true])])
}

/// FONT 1 with BITMAP_FONT (dpi, blob) and `ABC` on page 0.
fn bitmap_job(minor: u16, xetex: bool, dpi: u32, blob: &[u8]) -> Job {
    let mut job = Job::new(minor);
    job.settings(Settings::default());
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
    job.messages[at].1[0] = u8::from(xetex);
    let font = plain_font(5 * PT);
    job.font(1, &font, &[0, 41]).blob(2, blob);
    send_bitmaps(&mut job, 1, dpi, 2);
    let mut marks = Marks::default();
    marks.text(0, 50 * PT, 1, &font, b"ABC");
    page(&mut job, 0, &marks);
    job.render(0, 0, 1);
    job
}

#[test]
fn a_bitmap_font_is_a_type_3_font() {
    let got = bitmap_job(6, false, 600, &small_bitmaps()).pdf();
    let plain = text(got.clone());
    assert!(plain.contains("/Subtype /Type3\n/Name /F41\n/FontMatrix [0.01204 0 0 0.01204 0 0]\n/FontBBox [ -3 -4 12 2 ]"), "{plain}");
    let fonts = font_dictionaries(&got).concat();
    assert!(fonts.contains("41.53 0 1 0 12 2 d1\\0aq\\0a10 0 0 2 1 0 cm\\0aBI\\0a/W 10\\0a/H 2\\0a/IM true\\0a/BPC 1\\0a/D [1 0]\\0aID \\ff\\c0\\ff\\80\\0aEI\\0aQ"), "{fonts}");
    assert!(fonts.contains("41.53 0 -3 -4 -1 -3 d1"), "{fonts}");
    let got = bitmap_job(6, true, 600, &small_bitmaps()).pdf();
    let fonts = font_dictionaries(&got).concat();
    assert!(fonts.contains("41.5 0 1 -1 11 1 d1\\0aq\\0a10 0 0 2 1 -1 cm\\0aBI\\0a/W 10\\0a/H 2\\0a/IM true\\0a/BPC 1\\0aID \\00?\\00\\7f\\0aEI\\0aQ"), "{fonts}");
    assert!(fonts.contains("/FontBBox [-3 -5 11 1 ]"), "{fonts}");
}

/// Of a code given twice the last glyph counts.
#[test]
fn a_character_sent_twice() {
    let c = (b'C', 1, 1, -3, -4, vec![true]);
    let first = (b'A', 1, 1, 0, 0, vec![true]);
    let last = (b'A', 3, 1, 1, 1, vec![true; 3]);
    for xetex in [false, true] {
        let pdf = |glyphs: &[Bitmap]| bitmap_job(6, xetex, 600, &bitmap_blob(glyphs)).pdf();
        assert!(pdf(&[first.clone(), c.clone(), last.clone()]) == pdf(&[c.clone(), last.clone()]));
        // An empty one too: the character has no bitmap.
        let empty = (b'A', 0, 0, 0, 0, Vec::new());
        assert!(pdf(&[first.clone(), c.clone(), empty]) == pdf(&[c.clone()]));
    }
}

/// Spare bits do not reach the PDF.
#[test]
fn spare_bits_are_cleared() {
    let mut blob = small_bitmaps();
    let clean = bitmap_job(6, false, 600, &blob).pdf();
    // The second byte of A's first row, after count, code and four fields.
    assert_eq!(blob[4 + 17 + 1], 0xC0);
    blob[4 + 17 + 1] |= 0x3F;
    assert!(bitmap_job(6, false, 600, &blob).pdf() == clean);
}

#[test]
fn malformed_bitmaps_are_errors() {
    let good = small_bitmaps();
    let changed = |at: usize, value: u32| {
        let mut blob = good.clone();
        blob[at..at + 4].copy_from_slice(&value.to_le_bytes());
        blob
    };
    let mut cases: Vec<(u32, Vec<u8>)> = (0..good.len()).map(|length| (600, good[..length].to_vec())).collect();
    cases.push((600, [&good[..], &[0]].concat()));
    cases.push((71, good.clone()));
    cases.push((8001, good.clone()));
    cases.push((u32::MAX, good.clone()));
    for count in [257, u32::MAX] {
        cases.push((600, changed(0, count)));
    }
    // A's width, height, left and top.
    for (at, values) in [(5, [0, 32_768, u32::MAX]), (9, [0, 32_768, u32::MAX]), (13, [1 << 21, 0x7FFF_FFFF, 0x8000_0000]), (17, [1 << 21, 0x7FFF_FFFF, 0x8000_0000])] {
        for value in values {
            cases.push((600, changed(at, value)));
        }
    }
    for xetex in [false, true] {
        for (dpi, blob) in &cases {
            let (code, message) = error(&bitmap_job(6, xetex, *dpi, blob));
            assert!(code == 14 && message.contains("BITMAP_FONT 1"), "{code} {message}");
        }
        let (code, message) = error(&bitmap_job(5, xetex, 600, &good));
        assert!(code != 0, "{message}");
    }
    let replies = bitmap_job(5, false, 600, &good).run();
    assert!(matches!(&replies[0], Err((14, fields)) if fields[0].contains("needs NTPF 1.6")), "{replies:?}");
}

#[test]
fn one_resource_for_a_font_and_one_font_for_a_name() {
    let render = |build: &dyn Fn(&mut Job)| {
        let mut job = bitmap_job(6, false, 600, &small_bitmaps());
        let render = job.messages.pop().unwrap();
        build(&mut job);
        job.messages.push(render);
        job.run().pop().unwrap()
    };
    let code = |build: &dyn Fn(&mut Job)| render(build).err().map(|(code, _)| code);
    assert_eq!(code(&|_| {}), None);
    assert_eq!(code(&|job| send_bitmaps(job, 1, 600, 2)), Some(5));
    assert_eq!(code(&|job| {
        job.blob(9, format!("/E [{}] def", "/a".repeat(256)).as_bytes());
        send_named(job, 1, 9);
    }), Some(5));
    assert_eq!(code(&|job| send_bitmaps(job, 7, 600, 2)), Some(14));
    assert_eq!(code(&|job| {
        job.font(3, &plain_font(5 * PT), &[0, 42]);
        send_bitmaps(job, 3, 600, 99);
    }), Some(14));
    // Font 3 has font 1's name.
    let second = |job: &mut Job, size: i32, dict: u32, dpi: u32, blob: &[u8]| {
        let mut font = plain_font(5 * PT);
        font.size = size;
        job.font(3, &font, &[dict, 41]).blob(4, blob);
        send_bitmaps(job, 3, dpi, 4);
    };
    let good = small_bitmaps();
    let mut other = good.clone();
    *other.last_mut().unwrap() = 0;
    assert_eq!(code(&|job| second(job, 10 * PT, 0, 600, &good)), None);
    assert_eq!(code(&|job| second(job, 11 * PT, 0, 600, &good)), Some(14));
    assert_eq!(code(&|job| second(job, 10 * PT, 5, 600, &good)), Some(14));
    assert_eq!(code(&|job| second(job, 10 * PT, 0, 300, &good)), Some(14));
    assert_eq!(code(&|job| second(job, 10 * PT, 0, 600, &other)), Some(14));
    // An outline font of the name.
    assert_eq!(code(&|job| {
        job.font(3, &plain_font(5 * PT), &[0, 41]).blob(9, format!("/E [{}] def", "/a".repeat(256)).as_bytes());
        send_named(job, 3, 9);
    }), Some(14));
}

/// Size 0 has no pixels; the largest sizes keep a scale above 0.
#[test]
fn wild_sizes_of_a_bitmap_font() {
    for xetex in [false, true] {
        for (size, dpi, works) in [(0, 600, false), (100, 72, true), ((1 << 27) - 1, 8000, true)] {
            let mut job = bitmap_job(6, xetex, dpi, &small_bitmaps());
            let mut font = plain_font(5 * PT);
            font.size = size;
            let at = job.messages.iter().position(|(kind, _)| *kind == wire::FONT).unwrap();
            job.font(1, &font, &[0, 41]);
            job.messages[at] = job.messages.pop().unwrap();
            match job.run().pop().unwrap() {
                Ok(pdf) => {
                    let fonts = font_dictionaries(&pdf).concat();
                    assert!(works && !fonts.contains("/FontMatrix [0 0 0 0") && !fonts.contains("inf") && !fonts.contains("NaN"), "{size} {fonts}");
                }
                Err(error) => assert!(!works, "{size}: {error:?}"),
            }
        }
    }
}

/// As a virtual font's local font, in a form, expanded and with a
/// \pdffontattr; one dictionary with the number the job gives.
#[test]
fn a_bitmap_font_in_a_virtual_font() {
    let mut outer = one_glyph(3);
    outer.glyph(50 * PT, 10 * PT, 2, b'A').form(0, 20 * PT, 1, &one_glyph(3));
    let mut job = vf_job(6, 20, &outer);
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::TYPE1_NAMED).unwrap();
    job.messages.remove(at);
    job.blob(30, &small_bitmaps());
    send_bitmaps(&mut job, 1, 600, 30);
    let mut w = Writer::default();
    w.u32(1).bytes(b"/Foo 7");
    job.send(wire::FONT_ATTR, w);
    job.render(0, 0, 1);
    let pdf = text(job.pdf());
    assert_eq!(pdf.matches("/Subtype /Type3").count(), 1);
    assert!(pdf.contains("/Name /F1\n/Foo 7\n/FontMatrix"), "{pdf}");
    assert!(pdf.contains("1.020 0 0 1 "), "{pdf}");
    fuzz(&job, 1500);
}

#[test]
fn malformed_bitmap_jobs_are_errors() {
    for xetex in [false, true] {
        fuzz(&bitmap_job(6, xetex, 600, &small_bitmaps()), 3000);
    }
}

/// The same name and size with other bitmaps in the next job.
#[test]
fn a_bitmap_job_after_another_equals_the_job_alone() {
    for xetex in [false, true] {
        let mut blob = small_bitmaps();
        *blob.last_mut().unwrap() = 0;
        let mut first = bitmap_job(6, xetex, 600, &blob);
        let second = bitmap_job(6, xetex, 600, &small_bitmaps());
        let alone = second.pdf();
        assert!(first.pdf() != alone);
        first.messages.extend(second.messages.into_iter().skip(1));
        assert!(first.run()[1].as_ref().unwrap() == &alone);
    }
}

/// Literal modes and color stack commands that do not exist are errors.
#[test]
fn malformed_whatsits_are_errors() {
    let mut marks = one_glyph(1);
    whatsit(&mut marks, 0, 0, |w| {
        w.u8(1).u8(1).bytes(b"0 g");
    });
    whatsit(&mut marks, 0, 0, |w| {
        w.u8(2).u32(0).u8(1).bytes(b"1 g");
    });
    whatsit(&mut marks, 0, 0, |w| {
        w.u8(3).bytes(b"1 0 0 1");
    });
    for xetex in [false, true] {
        let mut job = bitmap_job(6, xetex, 600, &small_bitmaps());
        job.messages.truncate(job.messages.len() - 2);
        page(&mut job, 0, &marks);
        let page_payload = job.messages.last().unwrap().1.clone();
        job.render(0, 0, 1);
        job.pdf();
        let find = |needle: &[u8]| page_payload.windows(needle.len()).position(|part| part == needle).unwrap();
        for at in [find(b"\x01\x03\0\0\x000 g"), find(b"\x01\x03\0\0\x001 g")] {
            let mut job = Job { messages: job.messages.clone() };
            let index = job.messages.len() - 2;
            job.messages[index].1[at] = 9;
            assert_eq!(error(&job).0, 14);
        }
        fuzz(&job, 2000);
    }
}

// PAGE's `pageattr` in XeTeX mode.

/// An optional record of page `index` with this `pageattr`; its other
/// fields hold what no page has.
fn page_record(w: &mut Writer, index: u32, attr: Option<&[u8]>) {
    match attr {
        Some(attr) => w.u8(1).u32(index << 30).u32(7).u32(u32::MAX).u32(1).bytes(attr).bytes(b"no resources ("),
        None => w.u8(0),
    };
}

/// A XeTeX job of A5 pages of a red rule, the color set by page 0's color
/// stack and carried on; `pages` are the records' texts.
fn attr_job(minor: u16, pages: &[Option<&[u8]>]) -> Job {
    let mut job = Job::new(minor);
    job.settings(Settings::default());
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
    job.messages[at].1[0] = 1;
    let mut w = Writer::default();
    w.u32(1).u8(1).u8(1).bytes(b"<< /A 1 >>").u8(0).bytes(b"");
    job.send(wire::OBJECT, w);
    for (index, attr) in pages.iter().enumerate() {
        let mut marks = Marks::default();
        marks.special(b"pdf:pagesize width 420bp height 595bp");
        if index == 0 {
            whatsit(&mut marks, 0, 0, |w| {
                w.u8(2).u32(0).u8(0).bytes(b"1 0 0 rg");
            });
        }
        marks.rule(0, 50 * PT, 20 * PT, 10 * PT);
        let mut w = Writer::default();
        w.u32(index as u32).u32(0).u32(0);
        page_record(&mut w, index as u32, *attr);
        w.u32(marks.count()).out.extend_from_slice(marks.bytes());
        w.u32(0);
        job.send(wire::PAGE, w);
    }
    job.render(0, 0, pages.len() as u32);
    job
}

/// Each page's object, without its references to others, and content.
fn pages_of(pdf: &[u8]) -> Vec<(String, String)> {
    use crate::pdf::reader::{decode_stream, write_object, Obj, PdfFile};
    let file = PdfFile::parse(pdf.to_vec().into()).unwrap();
    let pages = file.pages().unwrap();
    pages
        .iter()
        .map(|page| {
            let mut entries: Vec<String> = Vec::new();
            for (key, value) in &page.dict.0 {
                if [&b"Parent"[..], b"Resources", b"Contents"].contains(&&**key) {
                    continue;
                }
                let mut text = Vec::new();
                write_object(value, &mut text, &mut |number, _| number as usize);
                entries.push(format!("/{} {}", String::from_utf8_lossy(key), String::from_utf8_lossy(&text)));
            }
            entries.sort();
            let contents = match page.dict.get(b"Contents").unwrap() {
                Obj::Array(items) => items.to_vec(),
                one => vec![one.clone()],
            };
            let mut content = Vec::new();
            for part in contents {
                let Obj::Stream(dict, raw) = file.resolve(&part).unwrap() else { panic!("no stream") };
                content.extend(decode_stream(&dict, &raw.data().unwrap(), Some(&file)).unwrap());
            }
            (entries.join(" "), String::from_utf8_lossy(&content).into_owned())
        })
        .collect()
}

#[test]
fn page_entries_go_into_the_page_object() {
    let plain = pages_of(&attr_job(6, &[None, None]).pdf());
    assert_eq!(plain[0].0, "/Type /Page");
    let group = b"/Group << /S /Transparency /CS /DeviceRGB /I true >> /Own 1 0 R /Not 900000 0 R";
    let got = pages_of(&attr_job(6, &[Some(b"/Rotate 90 /Type /X /Annots [] /Rotate 270"), Some(group)]).pdf());
    assert_eq!(got[0].0, "/Rotate 270 /Type /Page");
    assert!(got[1].0.contains("/S /Transparency") && got[1].0.contains("/Own 1 0 R") && got[1].0.contains("/Not null"), "{}", got[1].0);
    // One /MediaBox, the job's.
    let pdf = attr_job(6, &[None, Some(b"/MediaBox [0 0 100 200]")]).pdf();
    let page = &pages_of(&pdf)[1].0;
    assert!(page.matches("/MediaBox").count() == 1 && page.contains("100 200"), "{page}");
}

/// The record changes no page's content: not its colors, not its paper.
#[test]
fn page_entries_change_no_color() {
    let contents = |minor: u16, attrs: &[Option<&[u8]>]| pages_of(&attr_job(minor, attrs).pdf()).into_iter().map(|page| page.1).collect::<Vec<_>>();
    let plain = contents(6, &[None, None, None]);
    assert!(plain[0].contains("1 0 0 rg") && !plain[1].contains("1 0 0 rg"), "{plain:?}");
    let rotate: Option<&[u8]> = Some(b"/Rotate 90");
    assert_eq!(contents(6, &[rotate, rotate, rotate]), plain);
    assert_eq!(contents(6, &[None, rotate, Some(b"")]), plain);
    // An empty text gives the bytes of a page without the record.
    assert!(attr_job(6, &[None, Some(b" ")]).pdf() == attr_job(6, &[None, None]).pdf());
    // Up to 1.5 the record restates the color and is not read.
    assert_eq!(contents(5, &[None, None, None]), plain);
    let old = attr_job(5, &[None, Some(b"/Rotate ((")]).pdf();
    assert!(pages_of(&old)[1].1.contains("1 0 0 rg") && pages_of(&old)[1].0 == "/Type /Page");
}

#[test]
fn malformed_page_entries_are_errors() {
    for attr in [&b"/Rotate"[..], b">> endobj", b"/A (", b"90", b"/A [ /B"] {
        let (code, message) = error(&attr_job(6, &[None, Some(attr)]));
        assert!(code == 14 && message.contains("page 1: pageattr"), "{code} {message}");
    }
    fuzz(&attr_job(6, &[Some(b"/Rotate 90 /Group << /S /Transparency /I [true (a) <41>] >>"), Some(b"/A 1 0 R % x")]), 3000);
}

/// `pdf:put @thispage` as the XDV driver writes it.
#[test]
#[ignore = "needs TeX Live"]
fn page_entries_as_the_xdv_driver_writes_them() {
    let dir = work_dir("pageattr");
    let attr = "/Rotate 90 /Tabs /S /Group << /S /Transparency /CS /DeviceRGB /I true >>";
    let page = |special: &str| format!("\\shipout\\hbox{{\\special{{pdf:pagesize width 420bp height 595bp}}{special}\\vrule width20pt height10pt}}");
    let put = format!("\\special{{pdf:put @thispage << {attr} >>}}");
    std::fs::write(dir.join("t.tex"), format!("\\catcode`\\{{=1 \\catcode`\\}}=2 \\batchmode {}{}\\end\n", page(&put), page(""))).unwrap();
    run(&dir, "xetex", &["-ini", "-etex", "-no-pdf", "-interaction=batchmode", "t.tex"]);
    run(&dir, "xdvipdfmx", &["-q", "-o", "t.pdf", "t.xdv"]);
    let want = pages_of(&std::fs::read(dir.join("t.pdf")).unwrap());
    let got = pages_of(&attr_job(6, &[Some(attr.as_bytes()), None]).pdf());
    assert_eq!(want.iter().map(|page| &page.0).collect::<Vec<_>>(), got.iter().map(|page| &page.0).collect::<Vec<_>>());
}

// The fonts of an ERROR FONT_RESOURCE.

/// Fonts 1 to `count`, each with program 9, which no one can read, and the
/// TFM name `t⟨id⟩` (font 2 none, but a font file).
fn unreadable_job(minor: u16, xetex: bool, count: u32) -> Job {
    let mut job = Job::new(minor);
    job.settings(Settings::default());
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
    job.messages[at].1[0] = u8::from(xetex);
    job.blob(9, b"%!PS-AdobeFont-1.0: no program");
    for id in 1..=count {
        job.font(id, &plain_font(5 * PT), &[0, id]);
        let mut trailing = Writer::default();
        trailing.u8(0);
        match id {
            2 => trailing.u8(1).bytes(b"two.pfb"),
            _ => trailing.u8(0),
        };
        let name = format!("t{id}");
        job.type1(id, 9, None, Some(name.as_str()).filter(|_| id != 2), false, &trailing.out);
    }
    page(&mut job, 0, &one_glyph(1));
    job.render(0, 0, 1);
    job
}

#[test]
fn unreadable_fonts_are_named() {
    for xetex in [false, true] {
        let fields = |minor: u16, count: u32| match unreadable_job(minor, xetex, count).run().pop().unwrap() {
            Err((13, fields)) => fields,
            other => panic!("{other:?}"),
        };
        assert_eq!(fields(6, 3), ["InvalidPfb", "1", "t1", "InvalidPfb", "2", "two.pfb", "InvalidPfb", "3", "t3", "InvalidPfb"]);
        assert_eq!(fields(5, 3), ["InvalidPfb"]);
        assert_eq!(fields(6, 300).len(), 1 + 3 * 256);
    }
}

/// A made-up Type 1 program: its clear text and its private part, not yet
/// encrypted. The notice has the copyright sign of Latin-1, as PT Serif's.
fn made_up_program() -> (Vec<u8>, Vec<u8>) {
    let mut clear = b"%!PS-AdobeFont-1.0: MadeUp 1\r11 dict begin\r/FontInfo 2 dict dup begin\r/Notice (\xa9 Nobody) readonly def\rend readonly def\r".to_vec();
    clear.extend(b"/FontName /MadeUp def\r/PaintType 0 def\r/FontType 1 def\r/FontMatrix [0.001 0 0 0.001 0 0] readonly def\r");
    clear.extend(b"/Encoding 256 array\r0 1 255 {1 index exch /.notdef put} for\rdup 65 /A put\rreadonly def\r/FontBBox {0 0 500 700} readonly def\r");
    clear.extend(b"currentdict end\rcurrentfile eexec\r");
    let mut private = b"0000dup /Private 8 dict dup begin\r/RD {string currentfile exch readstring pop} executeonly def\r/ND {noaccess def} executeonly def\r".to_vec();
    private.extend(b"/NP {noaccess put} executeonly def\r/BlueValues [] def\r/StdVW [80] def\r/password 5839 def\r");
    private.extend(b"2 index /CharStrings 2 dict dup begin\r");
    // 0 500 hsbw, for A a bar, endchar.
    let bar = [139, 248, 136, 13, 139, 139, 21, 248, 136, 6, 248, 136, 7, 9, 14];
    for (name, code) in [(".notdef", &[139, 248, 136, 13, 14][..]), ("A", &bar)] {
        let code = eexec(&[b"0000", code].concat(), 4330);
        private.extend(format!("/{name} {} RD ", code.len()).bytes().chain(code).chain(*b" ND\r"));
    }
    private.extend(b"end\rend\rreadonly put\rnoaccess put\rdup/FontName get exch definefont pop\rmark currentfile closefile\r");
    (clear, private)
}

/// The encryption of Adobe Type 1 Font Format, chapter 7.
fn eexec(plain: &[u8], key: u16) -> Vec<u8> {
    let mut key = key;
    let encrypted = plain.iter().map(|byte| {
        let byte = byte ^ (key >> 8) as u8;
        key = key.wrapping_add(u16::from(byte)).wrapping_mul(52845).wrapping_add(22719);
        byte
    });
    encrypted.collect()
}

/// A .pfb file of these parts.
fn pfb(parts: &[(u8, &[u8])]) -> Vec<u8> {
    let mut out: Vec<u8> = parts.iter().flat_map(|(kind, part)| [&[0x80, *kind][..], &(part.len() as u32).to_le_bytes(), part].concat()).collect();
    out.extend([0x80, 3]);
    out
}

/// A page with an A of this program, whose segments have right lengths.
fn program_job(xetex: bool, whole: bool, clear: &[u8], private: &[u8]) -> Job {
    let zeros = [&b"0".repeat(512)[..], b"\rcleartomark\r"].concat();
    font_file_job(xetex, whole, &pfb(&[(1, clear), (2, &eexec(private, 55665)), (1, &zeros)]), None, b"A")
}

/// A page with these characters of a font file's program.
fn font_file_job(xetex: bool, whole: bool, program: &[u8], encoding: Option<&[u8]>, shown: &[u8]) -> Job {
    let mut job = Job::new(6);
    job.settings(Settings::default());
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
    job.messages[at].1[0] = u8::from(xetex);
    job.font(7, &plain_font(5 * PT), &[0, 7]).blob(9, program);
    if let Some(encoding) = encoding {
        job.blob(10, encoding);
    }
    job.type1(7, 9, encoding.map(|_| 10), Some("made"), whole, TYPE1_12);
    let mut marks = Marks::default();
    for &code in shown {
        marks.glyph(0, 10 * PT, 7, code);
    }
    page(&mut job, 0, &marks);
    job.render(0, 0, 1);
    job
}

/// TeX Live's PTF76F.pfb was refused for its notice.
#[test]
fn a_programs_notice_can_have_any_bytes() {
    let (clear, private) = made_up_program();
    for (xetex, whole) in [(false, false), (false, true), (true, false)] {
        let pdf = program_job(xetex, whole, &clear, &private).pdf();
        if !xetex {
            let program = crate::ntpf_tests::stream_object(&pdf, 3).1;
            let program = crate::pdf::inflate::inflate_zlib(&program, true, 1 << 20).unwrap();
            assert!(program.windows(8).any(|part| part == b"\xa9 Nobody"));
        }
        let pdf = text(pdf);
        assert!(pdf.contains(if xetex { "/Type1C" } else { "/FontFile " }), "{pdf}");
        assert!(xetex || whole || pdf.contains("/CharSet (/A)"), "{pdf}");
    }
}

/// As cmcyr7.pfb: codes that get their names by copies inside /Encoding.
#[test]
fn a_programs_encoding_copies_parts_of_itself() {
    let (clear, private) = made_up_program();
    let clear = String::from_utf8_lossy(&clear).replace('\u{fffd}', "c");
    let zeros = [&b"0".repeat(512)[..], b"\rcleartomark\r"].concat();
    // Whether these codes show the A, of an encoding with these copies.
    let shows = |copies: &str, codes: &[u8]| -> Vec<bool> {
        let clear = clear.replace("dup 65 /A put\r", &format!("dup 65 /A put\r{copies} "));
        let program = pfb(&[(1, clear.as_bytes()), (2, &eexec(&private, 55665)), (1, &zeros)]);
        codes.iter().map(|&code| text(font_file_job(false, false, &program, None, &[code]).pdf()).contains("/CharSet (/A)")).collect()
    };
    assert_eq!(shows("dup dup 60 10 getinterval 0 exch putinterval dup dup 127 exch 65 get put", &[0, 5, 65, 127]), [false, true, true, true]);
    // A copy of a copy, and copies onto themselves and in a circle.
    assert_eq!(shows("dup dup 65 1 getinterval 9 exch putinterval dup dup 10 exch 9 get put", &[9, 10, 65]), [true; 3]);
    assert_eq!(shows("dup dup 0 256 getinterval 0 exch putinterval dup dup 8 exch 65 get put dup dup 65 exch 8 get put", &[8, 65]), [true; 2]);
    // .notdef copied over a name; the name put after it stays.
    assert_eq!(shows("dup dup 0 256 getinterval 0 exch putinterval dup dup 65 exch 1 get put", &[65]), [false]);
    assert_eq!(shows("dup dup 65 exch 1 get put dup 65 /A put", &[65]), [true]);
    // Outside the array, or no numbers of it: nothing is copied.
    for copies in [
        "dup dup 60 200 getinterval 0 exch putinterval",
        "dup dup 60 10 getinterval 250 exch putinterval",
        "dup dup 256 exch 65 get put dup dup 5 exch 256 get put dup dup 65 exch 256 get put",
        "dup dup -1 70 getinterval 4 exch putinterval",
        "dup dup 18446744073709551615 18446744073709551615 getinterval 5 exch putinterval",
        "dup dup 65 1 getinterval 5 exch",
        "dup dup 65 1 getinterval",
        "dup dup 5 exch 65 get",
        "dup dup",
    ] {
        assert_eq!(shows(copies, &[5, 65]), [false, true], "{copies}");
    }
}

/// Heights that the clear text gives come before the TFM's.
#[test]
fn a_programs_own_heights() {
    let (clear, private) = made_up_program();
    let clear = String::from_utf8_lossy(&clear).replace('\u{fffd}', "c");
    let clear = clear.replace("/PaintType", "/Ascender 701 def\r/CapHeight 702.9 def\r/Descender -203 def\r/XHeight 404 def\r/PaintType");
    let zeros = [&b"0".repeat(512)[..], b"\rcleartomark\r"].concat();
    let program = pfb(&[(1, clear.as_bytes()), (2, &eexec(&private, 55665)), (1, &zeros)]);
    let pdf = text(font_file_job(false, false, &program, None, b"A").pdf());
    assert!(pdf.contains("/Ascent 701 /Descent -203 /CapHeight 702 ") && pdf.contains("/XHeight 404 "), "{pdf}");
}

/// pdfTeX takes a .pfa file, parts split in two, bytes after the end's mark
/// and a file without the mark: they give the same PDF.
#[test]
fn a_program_in_other_parts_is_the_same() {
    let (clear, private) = made_up_program();
    let private = eexec(&private, 55665);
    let zeros = [&b"0".repeat(512)[..], b"\rcleartomark\r"].concat();
    let parts = |parts: &[(u8, &[u8])], end: &[u8]| {
        let mut out: Vec<u8> = parts.iter().flat_map(|(kind, part)| [&[0x80, *kind][..], &(part.len() as u32).to_le_bytes(), part].concat()).collect();
        out.extend(end);
        out
    };
    let hex: String = private.iter().enumerate().map(|(at, byte)| format!("{byte:02X}{}", if at % 32 == 31 { "\r" } else { "" })).collect();
    let (a, b) = clear.split_at(100);
    let (c, d) = private.split_at(100);
    let programs = [
        parts(&[(1, &clear), (2, &private), (1, &zeros)], &[0x80, 3]),
        parts(&[(1, a), (1, b), (2, c), (2, d), (1, &zeros[..9]), (1, &zeros[9..])], &[0x80, 3]),
        parts(&[(1, &clear), (2, &private), (1, &zeros)], &[0x80, 3, b'\n', 0x1a]),
        parts(&[(1, &clear), (2, &private), (1, &zeros)], &[]),
        [&clear[..], hex.as_bytes(), &zeros].concat(),
    ];
    for (xetex, whole) in [(false, false), (false, true), (true, false)] {
        let first = font_file_job(xetex, whole, &programs[0], None, b"A").pdf();
        for program in &programs[1..] {
            assert!(font_file_job(xetex, whole, program, None, b"A").pdf() == first, "{xetex} {whole} {}", program.len());
        }
        // Cut anywhere, each is an error or the same program.
        for program in &programs {
            for cut in (0..program.len()).step_by(7) {
                match font_file_job(xetex, whole, &program[..cut], None, b"A").run().pop().unwrap() {
                    Err((code, fields)) => assert_eq!(code, 13, "{fields:?}"),
                    Ok(_) => assert!(cut > clear.len() + 300, "{cut} of {}", program.len()),
                }
            }
        }
    }
}

/// 100 fonts of one .pfa with one encoding in Latin-1: messages up to the
/// page, for the server's own test that they share what is made of the two.
pub(crate) fn fonts_of_one_pfa() -> Job {
    let (clear, private) = made_up_program();
    let hex: String = eexec(&private, 55665).iter().map(|byte| format!("{byte:02X}")).collect();
    let mut job = Job::new(6);
    job.settings(Settings::default());
    job.blob(9, &[&clear[..], hex.as_bytes(), &b"0".repeat(512), b"\rcleartomark\r"].concat()).blob(10, b"% \xa9\n/E [ /A ] def");
    for id in 1..=100 {
        job.font(id, &plain_font(5 * PT), &[0, id]).type1(id, 9, Some(10), Some("made"), false, TYPE1_12);
    }
    job
}

/// A TFM can have characters that the encoding lacks: pdfTeX shows .notdef.
/// An encoding file can be short and in Latin-1; a glyph's name can have any
/// character that needs no escape.
#[test]
fn characters_without_a_name_are_notdef() {
    let (mut clear, private) = made_up_program();
    let zeros = [&b"0".repeat(512)[..], b"\rcleartomark\r"].concat();
    let program = |clear: &[u8]| pfb(&[(1, clear), (2, &eexec(&private, 55665)), (1, &zeros)]);
    let show = |clear: &[u8], encoding: Option<&[u8]>, text: &[u8]| font_file_job(false, false, &program(clear), encoding, text).run().pop().unwrap();
    let pdf = text(show(&clear, None, b"AB").unwrap());
    assert!(pdf.contains("/CharSet (/.notdef/A)") && pdf.contains("/LastChar 66"), "{pdf}");
    let encoding = [&b"% \xa9\n/E [ "[..], &b"/B ".repeat(65), b"/A] def"].concat();
    let pdf = text(show(&clear, Some(&encoding), b"AZ").unwrap());
    assert!(pdf.contains("/CharSet (/A)") && pdf.contains("/Differences [65 /A 90 /.notdef ]"), "{pdf}");
    let long = [&b"/E [ "[..], &b"/A ".repeat(257), b"] def"].concat();
    assert!(show(&clear, Some(&long), b"A").is_err());
    let at = clear.windows(10).position(|part| part == b"dup 65 /A ").unwrap();
    for (name, taken) in [("pedal.*", true), ("a#41", false), ("a\\", false), ("a(", false), ("a\u{7f}", false), ("a\u{e9}", true), ("a\u{e9}#41", false)] {
        clear.splice(at.., format!("dup 65 /{name} put\rreadonly def\r/FontBBox {{0 0 500 700}} readonly def\rcurrentfile eexec\r").bytes());
        assert_eq!(show(&clear, None, b"A").is_ok(), taken, "{name}");
    }
}

/// Gudea-Italic has a glyph `C\u{92}rculo0`: an encoding file with this name
/// was refused. pdfTeX writes such a name as it is.
#[test]
fn a_glyphs_name_can_be_beyond_ascii() {
    let name = "C\u{92}rculo0";
    let (clear, private) = made_up_program();
    let replace = |data: &[u8], old: &[u8], new: String| {
        let at = data.windows(old.len()).position(|part| part == old).unwrap();
        [&data[..at], new.as_bytes(), &data[at + old.len()..]].concat()
    };
    let private = replace(&private, b"/A ", format!("/{name} "));
    let own = replace(&clear, b"dup 65 /A ", format!("dup 65 /{name} "));
    let zeros = [&b"0".repeat(512)[..], b"\rcleartomark\r"].concat();
    let encoding = format!("/E [ {}/{name}] def", "/.notdef ".repeat(65));
    for (clear, encoding) in [(&clear, Some(encoding.as_bytes())), (&own, None)] {
        let program = pfb(&[(1, clear), (2, &eexec(&private, 55665)), (1, &zeros)]);
        let pdf = font_file_job(false, false, &program, encoding, b"A").pdf();
        let (dictionary, stream) = crate::ntpf_tests::stream_object(&pdf, 3);
        let length1 = dictionary.split("/Length1 ").nth(1).unwrap().split_ascii_whitespace().next().unwrap().parse().unwrap();
        let subset = crate::pdf::inflate::inflate_zlib(&stream, true, 1 << 20).unwrap();
        let glyphs = crate::pdf::subset::Program::parse(&[&subset], [length1, subset.len() - length1, 0]).unwrap().glyphs();
        assert_eq!(glyphs.into_keys().collect::<Vec<_>>(), [b".notdef", name.as_bytes()]);
        let pdf = text(pdf);
        assert!(pdf.contains(&format!("/CharSet (/{name})")), "{pdf}");
        // The program's own encoding stays in it.
        let coded = [format!("/Differences [65 /{name} ]"), format!("dup 65 /{name} put\n")];
        assert!(if encoding.is_some() { pdf.contains(&coded[0]) } else { text(subset).contains(&coded[1]) }, "{pdf}");
        assert!(font_file_job(false, true, &program, encoding, b"A").run().pop().unwrap().is_ok());
        assert!(text(font_file_job(true, false, &program, encoding, b"A").pdf()).contains("/Type1C"));
    }
}

/// A PDF whose font CMR10 has this /CharSet, with this /MediaBox.
fn picture_with_a_font(charset: &str, media_box: &str) -> Vec<u8> {
    crate::image_tests::pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [{media_box}] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>").into_bytes(),
        crate::image_tests::stream("", b"BT /F1 10 Tf (A) Tj ET"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /CMR10 /FontDescriptor 6 0 R >>".to_vec(),
        format!("<< /Type /FontDescriptor /FontName /CMR10 /CharSet ({charset}) /FontFile 7 0 R >>").into_bytes(),
        crate::image_tests::stream("", b"%!"),
    ])
}

/// The made-up program under this /FontName.
fn program_named(name: &str) -> Vec<u8> {
    let (clear, private) = made_up_program();
    let at = clear.windows(7).position(|part| part == b"/MadeUp").unwrap();
    let clear = [&clear[..at], b"/", name.as_bytes(), &clear[at + 7..]].concat();
    pfb(&[(1, &clear), (2, &eexec(&private, 55665)), (1, &[&b"0".repeat(512)[..], b"\rcleartomark\r"].concat())])
}

/// That PDF as a picture; the map's CMR10 is the made-up program with an A.
fn replaced_font_job(charset: &str, media_box: &str) -> Job {
    let mut job = Job::new(2);
    job.settings(Settings::default());
    job.blob(1, &program_named("MadeUp")).blob(3, &picture_with_a_font(charset, media_box));
    crate::ntpf_tests::included(&mut job, 1, 3, &["CMR10"], Some(&[]), None);
    let mut marks = Marks::default();
    marks.image(0, 10 * PT, 1, 6_578_176, 6_578_176);
    job.page(0, &marks, None).render(0, 0, 1);
    job
}

/// The names in a picture's /CharSet were written as they came: a `)` among
/// them ended the string, and more keys could follow.
#[test]
fn a_pictures_charset_cannot_write_keys() {
    let written = |charset: &str| text(replaced_font_job(charset, "0 0 100 100").pdf());
    let plain = written("/A");
    assert!(plain.contains("/CharSet (/A)\n"), "{plain}");
    // The last begins with a blank, no name for pdfTeX either.
    for charset in ["/A/B\\)", "/A/B\\)/Z\\(", "/A/B#20x", "/A/\\\\", "/A/\\201", "/A/B C", "/A/>>", " /A"] {
        assert_eq!(written(charset), plain, "{charset}");
    }
    let none = written("/A\\)/Evil 1 /Z\\(");
    assert!(none.contains("/CharSet ()\n") && !none.contains("Evil"), "{none}");
    // pdfTeX lists a glyph that the map font lacks.
    assert!(written("/A/Foo").contains("/CharSet (/A/Foo)\n"));
}

/// A font of the document that shares a replaced font's descriptor has its
/// /FontName, escaped the same way.
#[test]
fn a_shared_font_name_is_escaped() {
    for (name, escaped) in [("MadeUp", "MadeUp"), ("C>>/E", "C#3E#3E#2FE"), ("C()#2", "C#28#29#232")] {
        let mut job = Job::new(3);
        job.settings(Settings { numbering: Some((15, None)), ..Settings::default() });
        job.blob(1, &program_named(name)).blob(2, &program_named("MadeUp")).blob(3, &picture_with_a_font("/A", "0 0 100 100"));
        job.font(7, &plain_font(5 * PT), &[6, 7]);
        job.type1(7, 2, None, None, false, &crate::ntpf_tests::type1_file("made.pfb"));
        crate::ntpf_tests::font_file_objects(&mut job, "made.pfb", 9, 14);
        crate::ntpf_tests::included(&mut job, 1, 3, &["CMR10"], Some(&[]), Some(&[[5, 11, 10, 9, 14]]));
        for number in [2, 8, 12, 13, 15] {
            crate::ntpf_tests::probe(&mut job, number);
        }
        job.page_object(4, 1);
        let mut marks = Marks::default();
        marks.glyph(0, 10 * PT, 7, b'A').image(0, 10 * PT, 1, 6_578_176, 6_578_176);
        job.page(0, &marks, Some((3, 5, Some(7)))).render(0, 0, 1);
        let pdf = text(job.pdf());
        let ends = |key: &str| pdf.matches(key).count();
        assert_eq!(crate::ntpf_tests::font_refs(&pdf, 6)[0], 9, "{pdf}");
        assert_eq!([ends(&format!("+{escaped} /FontDescriptor 9 0 R")), ends(&format!("+{escaped}\n/Flags"))], [1, 1], "{pdf}");
    }
}

/// A side of the box that is no finite number was written as `inf`.
#[test]
fn a_pictures_box_has_numbers() {
    let pdf = text(replaced_font_job("/A", &format!("0 0 1{} 100", "0".repeat(400))).pdf());
    assert!(pdf.contains("/BBox [0 0 0 100]"), "{pdf}");
}

/// Letters would be missing, or the whole job fail for one font.
#[test]
fn a_program_cut_short_is_named() {
    let (clear, private) = made_up_program();
    let end = private.windows(9).rposition(|part| part == b"closefile").unwrap() + 9;
    let glyphs = private.windows(8).rposition(|part| part == b" ND\rend\r").unwrap() + 8;
    let mut cuts: Vec<(&[u8], &[u8])> = (0..clear.len() - 1).map(|cut| (&clear[..cut], &private[..])).collect();
    cuts.extend((0..end).map(|cut| (&clear[..], &private[..cut])));
    for (clear, private) in cuts {
        for (xetex, whole) in [(false, false), (false, true), (true, false)] {
            if xetex && (glyphs - 1..end).contains(&private.len()) {
                // The XDV driver needs nothing after the glyphs.
                program_job(xetex, whole, clear, private).pdf();
                continue;
            }
            match program_job(xetex, whole, clear, private).run().pop().unwrap() {
                Err((13, fields)) => assert!(fields.len() == 4 && fields[1..3] == ["7", "made"], "{fields:?}"),
                other => panic!("{xetex} {whole} {} {} {:?}", clear.len(), private.len(), other.map(|_| "a PDF")),
            }
        }
    }
    for whole in [false, true] {
        program_job(false, whole, &clear, &private[..end]).pdf();
    }
}

/// Ways to write a program that pdfTeX takes and TeX Live's fonts don't
/// have. All its glyphs are found.
#[test]
fn a_program_in_unusual_writing() {
    let (clear, private) = made_up_program();
    let list = "/CharStrings 2 dict dup begin\r";
    let written = |new: &str| {
        let at = private.windows(list.len()).position(|part| part == list.as_bytes()).unwrap();
        [&private[..at], new.as_bytes(), &private[at + list.len()..]].concat()
    };
    let subrs = |count: &str| format!("/Subrs {count} dup 0 5 RD abcde NP\rdup 1 5 RD fghij NP\rND\u{d}2 index {list}");
    for new in [
        "/CharStrings 2. dict dup begin\r",
        "/CharStrings 2.0 dict dup begin\r",
        "/CharStrings 9 dict dup begin ",
        "/CharStrings 2 dict dup begin % note /A 1 RD\r",
        "/CharStrings 2 dict dup begin\r% note\r  % /A 1 RD\r\r  ",
        &subrs("2 array\r"),
        &subrs("2 array"),
        &subrs("2. array\r% dup 0 5 RD\r"),
    ] {
        let private = written(new);
        let encrypted = eexec(&private, 55665);
        let program = crate::pdf::subset::Program::parse(&[&clear, &encrypted], [clear.len(), encrypted.len(), 0]).unwrap();
        assert_eq!(program.glyph_names(), [&b".notdef"[..], b"A"].into(), "{new:?}");
        let subset = program.subset(&["A"].into(), &[(65, "A")], &mut Default::default(), 0);
        // The subset can be read again, and has them too.
        let plain = crate::pdf::inflate::inflate_zlib(&subset.packed, false, 1 << 20).unwrap();
        let again = crate::pdf::subset::Program::parse(&[&plain], subset.lengths).unwrap();
        assert_eq!(again.glyph_names(), program.glyph_names(), "{new:?}");
        for whole in [false, true] {
            program_job(false, whole, &clear, &private).pdf();
        }
        // The XDV driver cannot read every such count, nor can XeTeX mode.
        if let Err((code, _)) = program_job(true, false, &clear, &private).run().pop().unwrap() {
            assert!(code == 13 && new.contains("2."), "{new:?} {code}");
        }
    }
    // Only a font that is embedded whole need not be understood.
    let private = written(&format!("/Subrs [ ] def {list}"));
    program_job(false, true, &clear, &private).pdf();
    assert!(matches!(program_job(false, false, &clear, &private).run().pop().unwrap(), Err((13, _))));
}

/// Long lines where the lists begin, and a long notice.
#[test]
fn a_program_with_long_lines() {
    let (clear, private) = made_up_program();
    let list = b"/CharStrings 2 dict dup begin\r";
    let at = private.windows(list.len()).position(|part| part == list).unwrap();
    let words = b"a ".repeat(1_000_000);
    let start = std::time::Instant::now();
    let list_with = |words: &[u8]| [&private[..at], b"/Subrs 0 array ", words, b"\r", &list[..list.len() - 1], b" ", words, b"\r", &private[at + list.len()..]].concat();
    program_job(false, false, &clear, &list_with(&words)).pdf();
    // The glyphs on the line of the /Subrs are not found: named, no panic.
    let one_line = [&private[..at], b"/Subrs 0 array ", &private[at..]].concat();
    assert!(matches!(program_job(false, false, &clear, &one_line).run().pop().unwrap(), Err((13, _))));
    // Some fonts have the whole licence there.
    let clear = String::from_utf8_lossy(&clear).replace("Nobody", &"Nobody ".repeat(20_000)).into_bytes();
    for xetex in [false, true] {
        program_job(xetex, false, &clear, &private).pdf();
    }
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// The map's font for one of an included file, damaged.
#[test]
fn a_damaged_program_for_a_picture_is_named() {
    let (clear, private) = made_up_program();
    let file = crate::image_tests::fonts_at_one_place(1, 1, &crate::image_tests::stream("", b"a"), "", "");
    let end = private.windows(9).rposition(|part| part == b"closefile").unwrap() + 9;
    for (length, good) in [(private.len(), true), (end, true), (end - 1, false), (end / 2, false)] {
        let program = pfb(&[(1, &clear), (2, &eexec(&private[..length], 55665)), (1, b"cleartomark\r")]);
        match crate::ntpf_tests::mapped_image_job(&file, &program).run().pop().unwrap() {
            Ok(_) => assert!(good, "{length}"),
            Err((code, fields)) => {
                assert!(!good && code == 9, "{length} {code} {fields:?}");
                assert_eq!(fields, ["damaged Type 1 font file: included.pdf (image object 1)"]);
            }
        }
    }
}

/// The pages of one file, named by its bytes: what they use is copied once.
#[test]
fn pages_of_one_file_share_its_objects_in_xetex_mode() {
    let file = |color: &str| {
        let body = |id: u32, text: &str| format!("{id} 0 obj {text} endobj\n");
        let page = |id: u32| body(id, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /ExtGState << /G 5 0 R >> >> >>");
        let objects = [
            body(1, "<< /Type /Catalog /Pages 2 0 R >>"),
            body(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
            page(3),
            page(4),
            body(5, &format!("<< /Type /ExtGState /LW {color} >>")),
        ];
        format!("%PDF-1.4\n{}trailer << /Root 1 0 R /Size 6 >>\n%%EOF\n", objects.concat()).into_bytes()
    };
    let copies = |minor: u16, xetex: bool, last: u32| {
        let mut job = Job::new(minor);
        job.blob(3, &file("5")).blob(4, &file("5")).blob(5, &file("7")).settings(Settings::default());
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = u8::from(xetex);
        let mut marks = Marks::default();
        // Twice from one blob, from another of the same bytes under another
        // name, and from one of the same length.
        for (number, (blob, name, page)) in [(3, "a.pdf", 1u32), (3, "a.pdf", 2), (4, "b.pdf", 2), (5, "a.pdf", 1)].into_iter().enumerate() {
            let number = number as u32 + 1;
            crate::ntpf_tests::image14(&mut job, number, blob, name, &[], 0, 0);
            let object = &mut job.messages.last_mut().unwrap().1;
            let at = object.windows(name.len()).position(|part| part == name.as_bytes()).unwrap() + name.len() + 4;
            object[at..at + 4].copy_from_slice(&page.to_le_bytes());
            marks.image(0, 100 * PT, number as i32, 6_578_176, 6_578_176);
        }
        page(&mut job, 0, &marks);
        page(&mut job, 1, &marks);
        job.render(0, 0, last);
        let pdf = job.pdf();
        ["/LW 5", "/LW 7"].map(|entry| pdf.windows(entry.len()).filter(|part| *part == entry.as_bytes()).count())
    };
    for last in [1, 2] {
        assert_eq!(copies(4, true, last), [1, 1]);
        // pdfTeX keeps files of two names apart.
        assert_eq!(copies(4, false, last), [2, 1]);
    }
}

/// A program whose clear text can be read and whose glyphs cannot.
#[test]
#[ignore = "needs TeX Live"]
fn a_program_with_damaged_glyphs_is_named() {
    let font = Font::from_tfm(&tex_file("cmr10.tfm").unwrap(), Size::Design).unwrap();
    let good = tex_file("cmr10.pfb").unwrap();
    let start = good.windows(5).position(|part| part == b"eexec").unwrap() + 20;
    // One byte changed spoils what comes after it.
    for (from, count, xetex) in [(start, 20_000, false), (start, 20_000, true), (start + 15_000, 1, false), (start + 15_000, 1, true)] {
        let mut program = good.clone();
        program[from..from + count].iter_mut().for_each(|byte| *byte ^= 0x55);
        let mut job = Job::new(6);
        job.settings(Settings::default());
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = u8::from(xetex);
        job.font(7, &font, &[0, 7]).blob(9, &program).type1(7, 9, None, Some("cmr10"), false, TYPE1_12);
        page(&mut job, 0, &one_glyph(7));
        job.render(0, 0, 1);
        let reply = job.run().pop().unwrap();
        match reply {
            Err((13, fields)) => assert!(fields.len() == 4 && fields[1..3] == ["7", "cmr10"], "{fields:?}"),
            other => panic!("{xetex} {:?}", other.err()),
        }
    }
}

/// Objects in specials that nest without end are no objects.
#[test]
fn specials_nest_only_so_deep() {
    for open in ["[", "<< /A "] {
        for start in ["pdf:put @thispage << /A ", "pdf:obj @a ", "pdf:docinfo << /A ", "pdf:ann width 1pt height 1pt << /A ", "pdf:put @resources << /A "] {
            let mut job = Job::new(6);
            job.settings(Settings::default());
            let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
            job.messages[at].1[0] = 1;
            let mut marks = Marks::default();
            marks.special(format!("{start}{}", open.repeat(500_000)).as_bytes()).rule(0, PT, PT, PT);
            page(&mut job, 0, &marks);
            job.render(0, 0, 1);
            job.pdf();
        }
    }
}

/// An expanded copy has nothing of the TFM's variable length but the first
/// seven parameters: 16384 local fonts can be of one FONT.
#[test]
fn expanded_fonts_share_no_long_tables() {
    let font = Font::from_parts([0; 4], 0, 10 * PT, [None; 256], vec![PT; 32_000], [0; 256], [(0, 0); 256], vec![[0; 4]; 256], [0; 256]);
    let expanded = font.expanded(20);
    assert_eq!(expanded.parameters(), &[PT; 7]);
    assert_eq!(expanded.extensible(0), [0; 4]);
}

/// One TFM at three sizes: bitmaps, an outline font, and a font without
/// either, for which the job draws rules. Only the resource names count.
#[test]
#[ignore = "needs TeX Live"]
fn sizes_of_one_tfm_with_bitmaps_outlines_and_rules() {
    let sizes = [None, Some(12 * PT), Some(15 * PT)].map(|size| crate::ntpf_tests::tfm("cmr10", size));
    let job = |outline: u32, order: [usize; 3]| {
        let mut job = Job::new(6);
        job.settings(Settings::default());
        job.blob(1, &small_bitmaps()).blob(2, &crate::ntpf_tests::need("cmr10.pfb"));
        for index in order {
            let numbers = [[0, 4], [0, outline], [0, 12]][index];
            job.font(index as u32 + 1, &sizes[index], &numbers);
        }
        send_bitmaps(&mut job, 1, 600, 1);
        job.type1(2, 2, None, Some("cmr10"), false, &[0, 0]);
        let mut marks = Marks::default();
        let h = marks.text(0, 50 * PT, 1, &sizes[0], b"A");
        let h = marks.text(h, 50 * PT, 2, &sizes[1], b"A");
        marks.rule(h, 50 * PT, 5 * PT, 5 * PT);
        page(&mut job, 0, &marks);
        job.render(0, 0, 1);
        job
    };
    for order in [[0, 1, 2], [1, 0, 2], [2, 1, 0]] {
        let pdf = text(job(9, order).pdf());
        assert!(pdf.contains("/Subtype /Type3") && pdf.contains("/Name /F4\n") && pdf.contains("+CMR10"), "{pdf}");
        assert!(pdf.contains("/F4 ") && pdf.contains("/F9 ") && !pdf.contains("/F12 "), "{pdf}");
    }
    let (code, message) = error(&job(4, [0, 1, 2]));
    assert!(code == 14 && message.contains("an outline font has its name F4"), "{code} {message}");
}

/// NTPF 1.7, part 8: what the last DONE says is not drawn, as (font, code,
/// reason), and how many there are.
pub(crate) fn undrawn(server: &mut Server, job: &Job) -> (Vec<(String, u32, u8)>, u32) {
    let mut last = None;
    for (kind, payload) in &job.messages {
        if let Step::Reply(kind, payload) = server.handle(*kind, payload.clone()) {
            last = Some((kind, payload));
        }
    }
    let (kind, payload) = last.unwrap();
    assert_eq!(kind, wire::DONE, "{}", String::from_utf8_lossy(&payload));
    let mut r = Reader::new(&payload);
    assert_eq!(r.u8().unwrap(), 0);
    assert!(r.bytes().unwrap().starts_with(b"%PDF-"));
    let list = (0..r.u32().unwrap())
        .map(|_| {
            let font = match r.u8().unwrap() {
                1 => r.u32().unwrap().to_string(),
                2 => format!("{} {}", r.str().unwrap().to_owned(), r.u32().unwrap()),
                kind => panic!("a font of kind {kind}"),
            };
            (font, r.u32().unwrap(), r.u8().unwrap())
        })
        .collect();
    let total = r.u32().unwrap();
    assert!(r.is_empty());
    (list, total)
}

/// The job, its HELLO of `minor`.
fn of_minor(mut job: Job, minor: u16) -> Job {
    let hello = &mut job.messages[0].1;
    let at = hello.len() - 2;
    hello[at..].copy_from_slice(&minor.to_le_bytes());
    job
}

/// `made_up_program` as a file.
pub(crate) fn made_up_file() -> Vec<u8> {
    let (clear, private) = made_up_program();
    let zeros = [&b"0".repeat(512)[..], b"\rcleartomark\r"].concat();
    pfb(&[(1, &clear), (2, &eexec(&private, 55665)), (1, &zeros)])
}

#[test]
fn characters_that_are_not_drawn_are_named() {
    let program = made_up_file();
    // The program has an A and .notdef; its own encoding names 65 only.
    let encoding = b"/E [ /.notdef /A /Q ] def";
    for xetex in [false, true] {
        for whole in [false, true] {
            let mut server = Server::new();
            let mut named = |encoding: Option<&[u8]>, shown: &[u8]| undrawn(&mut server, &of_minor(font_file_job(xetex, whole, &program, encoding, shown), 7));
            let of = |list: &[(u32, u8)]| (list.iter().map(|&(code, reason)| ("7".to_owned(), code, reason)).collect::<Vec<_>>(), list.len() as u32);
            assert_eq!(named(None, b"AAA"), of(&[]));
            assert_eq!(named(None, b"BABC"), of(&[(66, 1), (67, 1)]));
            // Twice: what an earlier job left is used, but not repeated.
            for _ in 0..2 {
                assert_eq!(named(Some(encoding), &[2, 1, 0, 9, 2]), of(&[(2, 2), (0, 1), (9, 1)]));
            }
            assert_eq!(named(Some(encoding), &[1]), of(&[]));
        }
        // Up to 1.6 the reply ends with the PDF, the same one.
        let reply = |minor| {
            let mut server = Server::new();
            let mut last = Vec::new();
            for (kind, payload) in of_minor(font_file_job(xetex, false, &program, None, b"BABC"), minor).messages {
                if let Step::Reply(_, payload) = server.handle(kind, payload) {
                    last = payload;
                }
            }
            last
        };
        let (old, new) = (reply(6), reply(7));
        assert_eq!(old.len(), 5 + u32::from_le_bytes(old[1..5].try_into().unwrap()) as usize);
        assert_eq!(new.len(), old.len() + 8 + 2 * 10);
        assert_eq!(new[..old.len()], old);
    }
}

#[test]
fn bitmaps_and_packets_that_are_not_drawn_are_named() {
    for xetex in [false, true] {
        let mut job = Job::new(7);
        job.settings(Settings::default()).font(1, &plain_font(5 * PT), &[0, 1]).blob(2, &small_bitmaps());
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = u8::from(xetex);
        send_bitmaps(&mut job, 1, 600, 2);
        let mut marks = Marks::default();
        for code in 0..=255 {
            marks.glyph(0, 10 * PT, 1, code);
        }
        page(&mut job, 0, &marks);
        job.render(0, 0, 1);
        let (list, total) = undrawn(&mut Server::new(), &job);
        let sent = u32::from_le_bytes(small_bitmaps()[..4].try_into().unwrap());
        assert!(total == 256 - sent && list.len() as u32 == total && list.iter().all(|(font, _, reason)| font == "1" && *reason == 2), "{list:?}");
    }
    // An expanded virtual font is the font it expands, in both modes.
    for (font, amount, mode) in [(2, 0, 0), (3, 100, 0), (3, 100, 1)] {
        let mut marks = Marks::default();
        marks.glyph(0, 10 * PT, font, b'A').glyph(0, 10 * PT, font, b'Q');
        let mut job = vf_job(7, amount, &marks);
        job.render(mode, 0, 1);
        // Font 1, its base, has no program: nothing is known of it.
        assert_eq!(undrawn(&mut Server::new(), &job), (vec![("2".to_owned(), 81, 3)], 1), "{font} {mode}");
    }
}

/// The first 256 in the order of the pages, and how many there are.
#[test]
fn many_characters_that_are_not_drawn() {
    let program = made_up_file();
    for xetex in [false, true] {
        let mut job = Job::new(7);
        job.settings(Settings::default()).blob(9, &program);
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = u8::from(xetex);
        for (index, id) in [5, 4, 3].into_iter().enumerate() {
            job.font(id, &plain_font(5 * PT), &[0, id]);
            // Font 4 shares its PDF font with 5 and is named itself.
            job.blob(10 + id, format!("/E [ /Q{} /A ] def", id.max(4)).as_bytes());
            job.type1(id, 9, Some(10 + id.max(4)), Some("made"), false, TYPE1_12);
            let mut marks = Marks::default();
            for code in (0..=255).rev() {
                // The page's first character is a font's of the page before.
                marks.glyph(0, 10 * PT, if code == 255 { 5 } else { id }, code);
            }
            page(&mut job, index as u32, &marks);
        }
        job.render(0, 0, 3);
        let lacks = |id: u32, from: u32| (0..=from).rev().filter(|code| *code != 1).map(move |code| (id.to_string(), code, if code == 0 { 2 } else { 1 }));
        let want: Vec<_> = lacks(5, 255).chain(lacks(4, 254)).take(256).collect();
        let (list, total) = undrawn(&mut Server::new(), &job);
        assert_eq!((list, total), (want, 255 + 254 + 254), "{xetex}");
        // Only the pages written.
        job.messages.pop();
        job.render(0, 2, 3);
        let want: Vec<_> = [("5".to_owned(), 255, 1)].into_iter().chain(lacks(3, 254)).collect();
        assert_eq!(undrawn(&mut Server::new(), &job), (want, 255), "{xetex}");
    }
}

/// Inside packets it is the base font's character; a TFM can lack it too.
#[test]
fn what_a_packet_asks_for() {
    let mut font = plain_font(5 * PT);
    font = Font::from_parts([0; 4], 10 * PT, 10 * PT, std::array::from_fn(|code| font.glyph(code as u8).filter(|_| code != 67)), vec![0; 7], [0; 256], [(0, 0); 256], Vec::new(), [PT / 2 * 16; 256]);
    for (xetex, mode) in [(false, 0), (false, 1), (true, 0)] {
        let mut job = Job::new(7);
        job.settings(Settings::default()).blob(9, &made_up_file());
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = u8::from(xetex);
        job.font(1, &font, &[0, 1]).font(2, &plain_font(15 * PT), &[0, 2]);
        job.type1(1, 9, None, Some("made"), false, TYPE1_12);
        // set2 with a code of two bytes.
        send_vf(&mut job, 2, 10, &vf_bytes(1, &[(b'A', b"ABCA"), (b'B', &[129, 1, 2, b'B'])]), &[Some(1)]);
        for (index, codes) in [&b"A"[..], b"ZBA"].into_iter().enumerate() {
            let mut marks = Marks::default();
            for &code in codes {
                marks.glyph(0, 10 * PT, 2, code);
            }
            page(&mut job, index as u32, &marks);
        }
        job.render(mode, 0, 2);
        let want = [(1, 66, 1), (1, 67, 4), (2, 90, 3), (1, 258, 4)];
        let want: Vec<_> = want.into_iter().map(|(font, code, reason): (u32, _, _)| (font.to_string(), code, reason)).collect();
        assert_eq!(undrawn(&mut Server::new(), &job), (want, 4), "{xetex} {mode}");
    }
}

/// As docs/NTPF-1.7.md says.
#[test]
fn the_longest_list() {
    assert_eq!(crate::undrawn::MOST_BYTES, 265_736);
}

#[test]
fn malformed_jobs_with_characters_that_are_not_drawn() {
    let program = made_up_file();
    for xetex in [false, true] {
        fuzz(&of_minor(font_file_job(xetex, false, &program, Some(b"/E [ /.notdef /A /Q ] def"), &[2, 1, 0, 9]), 7), 1000);
    }
    let mut marks = Marks::default();
    marks.glyph(0, 10 * PT, 3, b'A').glyph(0, 10 * PT, 3, b'Q');
    let mut job = vf_job(7, 100, &marks);
    job.render(0, 0, 1);
    fuzz(&job, 1000);
}
