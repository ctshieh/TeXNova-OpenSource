// SPDX-License-Identifier: GPL-2.0-or-later
//! NTPF 1.6. The tests marked "needs TeX Live" run pdfTeX over a small
//! document, build the job its engine would send, and compare the PDFs.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::font::{Font, Size};
use crate::ntpf_tests::{content_streams, font_resource_names, tex_file, Job, Marks, Settings, PT, TYPE1_12};
use crate::vf::VirtualFont;
use crate::wire::{self, Writer};

/// A directory of one test's own.
fn work_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("novatex-pdf-16-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &PathBuf, program: &str, args: &[&str]) {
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

/// The page as poppler draws it at 600 dpi, and its text.
fn drawn(dir: &PathBuf, name: &str, pdf: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let file = format!("{name}.pdf");
    std::fs::write(dir.join(&file), pdf).unwrap();
    let poppler = |program: &str, args: &[&str]| {
        std::process::Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|error| panic!("{program}: {error} (needs poppler)")).stdout
    };
    (poppler("pdftoppm", &["-r", "600", "-gray", &file]), poppler("pdftotext", &["-raw", &file, "-"]))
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

// Without TeX Live: fonts and virtual fonts made here.

/// A font of 256 characters 5pt wide at 10pt.
fn plain_font(width: i32) -> Font {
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

fn error(job: &Job) -> (u8, String) {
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
fn fuzz(job: &Job, rounds: usize) {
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
        assert!(result.is_ok(), "round {round} panicked");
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
