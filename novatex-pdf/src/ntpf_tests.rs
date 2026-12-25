// SPDX-License-Identifier: GPL-2.0-or-later
//! Whole NTPF jobs over TeX Live's fonts: the 1.1 jobs whose PDF must not
//! change (their MD5s were taken from the NTPF 1.1 backend), and the
//! 1.3 additions. The tests need TeX Live (kpsewhich) and are ignored
//! without it; run them with `cargo test -- --include-ignored`.
//! With NTPF_CORPUS set to a directory, each job is also written there as
//! a recorded stream (`<name>.ntpf`), for replay through a built binary.

use crate::font::{Font, Size};
use crate::server::{Server, Step};
use crate::wire::{self, Reader, Writer};

/// Says that a test, or a part of it, did not run for want of `what`. Not
/// by eprintln!, whose output cargo hides when the test passes.
pub(crate) fn skipped(test: &str, what: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{test}: skipped, {what}");
}

pub(crate) fn tex_file(name: &str) -> Option<Vec<u8>> {
    let output = std::process::Command::new("kpsewhich").arg(name).output().ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    std::fs::read(path).ok()
}

pub(crate) fn need(name: &str) -> Vec<u8> {
    tex_file(name).unwrap_or_else(|| panic!("{name}: not found by kpsewhich (needs TeX Live)"))
}

pub(crate) fn tfm(name: &str, size: Option<i32>) -> Font {
    Font::from_tfm(&need(&format!("{name}.tfm")), size.map_or(Size::Design, Size::At)).unwrap()
}

pub(crate) const PT: i32 = 65536;

/// A page's marks, as NTPF encodes them.
#[derive(Default)]
pub(crate) struct Marks {
    count: u32,
    out: Writer,
}

impl Marks {
    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.out.out
    }

    pub(crate) fn glyph(&mut self, h: i32, v: i32, font: u32, code: u8) -> &mut Self {
        self.count += 1;
        self.out.u8(1).u32(h as u32).u32(v as u32).u32(font).u8(code);
        self
    }

    /// Glyphs of `text` from `h`, each advanced by its width in `metrics`.
    pub(crate) fn text(&mut self, h: i32, v: i32, font: u32, metrics: &Font, text: &[u8]) -> i32 {
        let mut h = h;
        for &code in text {
            self.glyph(h, v, font, code);
            h += metrics.glyph(code).unwrap().width;
        }
        h
    }

    pub(crate) fn rule(&mut self, h: i32, v: i32, width: i32, height: i32) -> &mut Self {
        self.count += 1;
        self.out.u8(2).u32(h as u32).u32(v as u32).u32(width as u32).u32(height as u32);
        self
    }

    pub(crate) fn special(&mut self, text: &[u8]) -> &mut Self {
        self.special_at(0, 0, text)
    }

    pub(crate) fn special_at(&mut self, h: i32, v: i32, text: &[u8]) -> &mut Self {
        self.count += 1;
        self.out.u8(3).u32(h as u32).u32(v as u32).bytes(text);
        self
    }

    pub(crate) fn literal(&mut self, h: i32, v: i32, text: &[u8]) -> &mut Self {
        self.count += 1;
        self.out.u8(4).u32(h as u32).u32(v as u32).u8(1).u8(0).bytes(text);
        self
    }

    pub(crate) fn image(&mut self, h: i32, v: i32, object: i32, width: i32, height: i32) -> &mut Self {
        self.count += 1;
        self.out.u8(5).u32(h as u32).u32(v as u32).u32(object as u32).u32(width as u32).u32(height as u32);
        self
    }

    /// Tag 10: glyphs of the NATIVE font `key`, each with its offset.
    pub(crate) fn native(&mut self, h: i32, v: i32, key: u64, glyphs: &[(u16, i32)]) -> &mut Self {
        self.count += 1;
        self.out.u8(10).u32(h as u32).u32(v as u32).u64(key).u32(glyphs.len() as u32);
        for &(glyph, x) in glyphs {
            self.out.u16(glyph).u16(0).u32(x as u32).u32(0);
        }
        self
    }

    /// Tag 11: the same with its text.
    pub(crate) fn native_text(&mut self, h: i32, v: i32, key: u64, glyphs: &[(u16, i32)], text: &[u16]) -> &mut Self {
        let at = self.out.out.len();
        self.native(h, v, key, glyphs);
        self.out.out[at] = 11;
        self.out.u32(text.len() as u32);
        for &unit in text {
            self.out.u16(unit);
        }
        self
    }

    pub(crate) fn form(&mut self, h: i32, v: i32, object: i32, inner: &Marks) -> &mut Self {
        self.count += 1;
        self.out.u8(6).u32(h as u32).u32(v as u32).u32(object as u32);
        self.out.u32(inner.count);
        self.out.out.extend_from_slice(&inner.out.out);
        self
    }
}

/// A recorded NTPF stream.
pub(crate) struct Job {
    pub(crate) messages: Vec<(u8, Vec<u8>)>,
}

/// SETTINGS' fields, with defaults for a pdfTeX-mode job.
pub(crate) struct Settings<'a> {
    pub(crate) gen_to_unicode: bool,
    pub(crate) glyph_lists: &'a [u32],
    /// NTPF 1.1: last, ID.
    pub(crate) numbering: Option<(u32, Option<&'a [u8]>)>,
    /// The open action's object, the first top-level outline.
    pub(crate) outlines: (Option<i32>, i32),
    /// \pdfinfo's text, \pdfinfoomitdate > 0.
    pub(crate) info: (&'a [u8], bool),
    /// \pdfcatalog's text.
    pub(crate) catalog: &'a [u8],
    /// \pdfglyphtounicode's pairs, as `glyphtounicode.tex` gives them.
    pub(crate) glyph_unicode: &'a [(Vec<u8>, Vec<u8>)],
}

impl Default for Settings<'_> {
    fn default() -> Self {
        Self { gen_to_unicode: false, glyph_lists: &[], numbering: None, outlines: (None, 0), info: (b"", false), catalog: b"", glyph_unicode: &[] }
    }
}

impl Job {
    pub(crate) fn new(minor: u16) -> Self {
        let mut job = Self { messages: Vec::new() };
        let mut w = Writer::default();
        w.out.extend_from_slice(wire::MAGIC);
        w.u16(1).u16(minor);
        job.send(wire::HELLO, w);
        job.send(wire::JOB, Writer::default());
        job
    }

    pub(crate) fn send(&mut self, kind: u8, w: Writer) -> &mut Self {
        self.messages.push((kind, w.out));
        self
    }

    pub(crate) fn blob(&mut self, id: u32, data: &[u8]) -> &mut Self {
        let mut w = Writer::default();
        w.u32(id).bytes(data);
        self.send(wire::BLOB, w)
    }

    pub(crate) fn settings(&mut self, settings: Settings<'_>) -> &mut Self {
        let mut w = Writer::default();
        w.u8(0).u32(0).u32(0).u32(0).u32(0).u8(0).u8(u8::from(settings.gen_to_unicode)).u8(u8::from(settings.info.1));
        w.bytes(b"D:20261217120000Z").bytes(b"D:20261217120000Z").bytes(b" XeTeX output 2026.12.17:1200");
        w.u8(0).u8(0).u32(0).u32(0);
        w.bytes(b"").bytes(settings.catalog).bytes(settings.info.0).bytes(b"").bytes(b"");
        match settings.outlines.0 {
            Some(action) => w.u8(1).u32(action as u32),
            None => w.u8(0),
        };
        w.u32(settings.outlines.1 as u32);
        w.u32(1).bytes(b"0 g 0 G").u8(2).u8(1);
        w.u32(settings.glyph_unicode.len() as u32);
        for (name, value) in settings.glyph_unicode {
            w.bytes(name).bytes(value);
        }
        w.u32(settings.glyph_lists.len() as u32);
        for id in settings.glyph_lists {
            w.u32(*id);
        }
        if let Some((last, id)) = settings.numbering {
            w.u32(last);
            match id {
                Some(id) => w.u8(1).bytes(id),
                None => w.u8(0),
            };
        }
        self.send(wire::SETTINGS, w)
    }

    /// FONT, then `trailing` (1.1: the dictionary; 1.3: dictionary, name).
    pub(crate) fn font(&mut self, id: u32, font: &Font, trailing: &[u32]) -> &mut Self {
        let mut w = Writer::default();
        w.u32(id).out.extend_from_slice(&font.checksum);
        w.u32(font.design_size as u32).u32(font.size as u32);
        for code in 0..=255u8 {
            match font.glyph(code) {
                Some(glyph) => w.u8(1).u32(glyph.width as u32).u32(glyph.height as u32).u32(glyph.depth as u32),
                None => w.u8(0),
            };
        }
        w.u32(font.parameters().len() as u32);
        for parameter in font.parameters() {
            w.u32(*parameter as u32);
        }
        for code in 0..=255u8 {
            w.u32(font.char_italic(code) as u32);
        }
        let mut extensibles = 0;
        for code in 0..=255u8 {
            let (tag, remainder) = font.char_tag(code);
            w.u8(tag).u8(remainder);
            if tag == crate::font::EXT_TAG {
                extensibles = extensibles.max(usize::from(remainder) + 1);
            }
        }
        w.u32(extensibles as u32);
        for index in 0..extensibles {
            w.out.extend_from_slice(&font.extensible(index as u8));
        }
        for code in 0..=255u8 {
            w.u32(font.fix_width(code) as u32);
        }
        for value in trailing {
            w.u32(*value);
        }
        self.send(wire::FONT, w)
    }

    /// TYPE1 with its 1.0 fields; `trailing` is appended as it is.
    pub(crate) fn type1(&mut self, font: u32, program: u32, text: Option<u32>, tfm: Option<&str>, whole: bool, trailing: &[u8]) -> &mut Self {
        let mut w = Writer::default();
        w.u32(font).u8(0).u32(program);
        match text {
            Some(id) => w.u8(1).u32(id),
            None => w.u8(0),
        };
        match tfm {
            Some(name) => w.u8(1).bytes(name.as_bytes()),
            None => w.u8(0),
        };
        w.u8(u8::from(whole));
        w.out.extend_from_slice(trailing);
        self.send(wire::TYPE1, w)
    }

    /// A PDF-mode page of A4 with \pdfhorigin and \pdfvorigin 1in.
    pub(crate) fn page(&mut self, index: u32, marks: &Marks, numbers: Option<(u32, u32, Option<u32>)>) -> &mut Self {
        let mut w = Writer::default();
        w.u32(index).u32((100 * PT) as u32).u32((100 * PT) as u32);
        w.u8(1).u32(38_853_888).u32(55_206_683).u32(4_736_286).u32(4_736_286).bytes(b"").bytes(b"");
        w.u32(marks.count);
        w.out.extend_from_slice(&marks.out.out);
        w.u32(0);
        if let Some((resources, contents, node)) = numbers {
            w.u32(resources).u32(contents);
            match node {
                Some(node) => w.u8(1).u32(node),
                None => w.u8(0),
            };
        }
        self.send(wire::PAGE, w)
    }

    pub(crate) fn page_object(&mut self, number: u32, page: i32) -> &mut Self {
        let mut w = Writer::default();
        w.u32(number).u8(7).u32(page as u32);
        self.send(wire::OBJECT, w)
    }

    pub(crate) fn render(&mut self, mode: u8, first: u32, end: u32) -> &mut Self {
        let mut w = Writer::default();
        w.u8(mode).u32(first).u32(end).u8(0);
        self.send(wire::RENDER, w)
    }

    /// The stream as a file holds it.
    pub(crate) fn recorded(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (kind, payload) in &self.messages {
            wire::write_message(&mut out, *kind, payload).unwrap();
        }
        out
    }

    /// Every reply: the PDFs of DONE, or the ERROR's code and fields.
    pub(crate) fn run(&self) -> Vec<Result<Vec<u8>, (u8, Vec<String>)>> {
        self.run_on(Server::new())
    }

    /// NTPF 1.7, part 6: whichever test it is, an ERROR 9 names a picture
    /// that the job has, by its file and number.
    fn names_a_picture(&self, fields: &[String]) {
        let named = self.messages.iter().filter(|(kind, _)| *kind == wire::OBJECT).any(|(_, payload)| {
            let mut r = Reader::new(payload);
            let mut picture = || {
                let number = r.u32().ok()?;
                if r.u8().ok()? != 3 {
                    return None;
                }
                r.bytes().ok()?;
                for _ in 0..4 {
                    r.i32().ok()?;
                }
                let name: String = String::from_utf8_lossy(r.bytes().ok()?).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
                Some(format!(": {name} (image object {number})"))
            };
            picture().is_some_and(|end| fields[0].len() > end.len() && fields[0].ends_with(&end))
        });
        assert!(named && fields.len() == 1, "ERROR 9 names no picture: {fields:?}");
    }

    pub(crate) fn run_on(&self, mut server: Server) -> Vec<Result<Vec<u8>, (u8, Vec<String>)>> {
        let mut replies = Vec::new();
        for (kind, payload) in &self.messages {
            match server.handle(*kind, payload.clone()) {
                Step::Reply(wire::DONE, payload) => {
                    let mut r = Reader::new(&payload);
                    assert_eq!(r.u8().unwrap(), 0);
                    replies.push(Ok(r.bytes().unwrap().to_vec()));
                }
                Step::Reply(wire::ERROR, payload) => {
                    let mut r = Reader::new(&payload);
                    let code = r.u8().unwrap();
                    let fields: Vec<String> = (0..r.count().unwrap()).map(|_| r.str().unwrap().to_owned()).collect();
                    if code == 9 {
                        self.names_a_picture(&fields);
                    }
                    replies.push(Err((code, fields)));
                }
                _ => {}
            }
        }
        replies
    }

    /// The last RENDER's PDF; panics on an ERROR.
    pub(crate) fn pdf(&self) -> Vec<u8> {
        match self.run().pop().expect("no reply") {
            Ok(pdf) => pdf,
            Err(error) => panic!("ERROR {error:?}"),
        }
    }

    pub(crate) fn record(&self, name: &str) {
        if let Some(dir) = std::env::var_os("NTPF_CORPUS") {
            std::fs::write(std::path::Path::new(&dir).join(format!("{name}.ntpf")), self.recorded()).unwrap();
        }
    }
}

pub(crate) fn md5_hex(data: &[u8]) -> String {
    crate::pdf::subset::md5(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An object's text, `n 0 obj` to `endobj`.
pub(crate) fn object_text(pdf: &str, number: usize) -> &str {
    let start = pdf.find(&format!("\n{number} 0 obj\n")).unwrap_or_else(|| panic!("object {number} missing"));
    let rest = &pdf[start + 1..];
    &rest[..rest.find("endobj").unwrap()]
}

/// Every stream's text between `stream` and `endstream` that holds a BT.
pub(crate) fn content_streams(pdf: &str) -> Vec<&str> {
    pdf.split("stream\n").filter_map(|part| part.split("\nendstream").next()).filter(|text| text.contains("BT\n")).collect()
}

// The 1.1 corpus.

/// cmr10, cmr10 at 12pt, cmbx10 and a second FONT of cmr10 (as a copied
/// font is sent in 1.1), each with its own TYPE1; two pages, a rule and a
/// literal; numbered as pdfTeX numbers it when `numbered`.
pub(crate) fn fonts_job(minor: u16, numbered: bool, font_trailing: impl Fn(u32) -> Vec<u32>) -> Job {
    let r10 = tfm("cmr10", None);
    let r12 = tfm("cmr10", Some(12 * PT));
    let bx = tfm("cmbx10", None);
    let mut job = Job::new(minor);
    job.blob(1, &need("cmr10.pfb")).blob(2, &need("cmbx10.pfb"));
    // Objects: 1 res, 2 page, 3 contents, 4 node; 5 cmr10's dictionary,
    // 6 cmbx10's; page 2: 7 res, 8 page, 9 contents.
    job.settings(Settings { numbering: numbered.then_some((9, None)), ..Settings::default() });
    for (id, font) in [(1, &r10), (2, &r12), (3, &bx), (4, &r10)] {
        job.font(id, font, &font_trailing(id));
    }
    for (font, program) in [(1, 1), (2, 1), (3, 2), (4, 1)] {
        job.type1(font, program, None, None, false, if numbered { &[0] } else { &[] });
    }
    if numbered {
        job.page_object(2, 1).page_object(8, 2);
    }
    let mut marks = Marks::default();
    let mut h = 0;
    for (font, metrics, text) in [(1, &r10, b"Ab"), (2, &r12, b"Cd"), (3, &bx, b"Ef"), (1, &r10, b"Gh"), (4, &r10, b"Ij"), (1, &r10, b"Kl")] {
        h = marks.text(h, 10 * PT, font, metrics, text);
    }
    marks.text(0, 22 * PT, 4, &r10, b"AV");
    marks.text(30 * PT, 22 * PT, 1, &r10, b"AV");
    marks.rule(0, 30 * PT, 50 * PT, PT / 2);
    marks.literal(0, 40 * PT, b"0 0 1 rg");
    marks.text(0, 50 * PT, 3, &bx, b"Wq");
    job.page(0, &marks, numbered.then_some((1, 3, Some(4))));
    let mut marks = Marks::default();
    let h = marks.text(0, 10 * PT, 3, &bx, b"xy");
    marks.text(h, 10 * PT, 2, &r12, b"zz");
    job.page(1, &marks, numbered.then_some((7, 9, None)));
    job
}

/// Times through its map line: utmr8a.pfb with 8r.enc, ToUnicode from
/// the glyph lists.
pub(crate) fn encoded_job(minor: u16) -> Job {
    let tm = tfm("ptmr8r", None);
    let mut job = Job::new(minor);
    job.blob(1, &need("utmr8a.pfb")).blob(2, &need("8r.enc"));
    job.blob(3, &need("texglyphlist.txt")).blob(4, &need("pdfglyphlist.txt")).blob(5, &need("glyphlist.txt"));
    job.settings(Settings { gen_to_unicode: true, glyph_lists: &[3, 4, 5], ..Settings::default() });
    job.font(1, &tm, &[]);
    job.type1(1, 1, Some(2), Some("ptmr8r"), false, &[]);
    let mut marks = Marks::default();
    marks.text(0, 10 * PT, 1, &tm, b"Times, \x93quoted\x94 fi.");
    job.page(0, &marks, None);
    job
}

/// A form showing two fonts, used on two pages.
pub(crate) fn form_job(minor: u16, font_trailing: impl Fn(u32) -> Vec<u32>) -> Job {
    let r10 = tfm("cmr10", None);
    let bx = tfm("cmbx10", None);
    let mut job = Job::new(minor);
    job.blob(1, &need("cmr10.pfb")).blob(2, &need("cmbx10.pfb"));
    job.settings(Settings::default());
    job.font(1, &r10, &font_trailing(1)).font(2, &bx, &font_trailing(2));
    job.type1(1, 1, None, None, false, &[]).type1(2, 2, None, None, false, &[]);
    let mut w = Writer::default();
    w.u32(1).u8(4).u32(1).bytes(b"").bytes(b"").u32(1);
    w.u32((20 * PT) as u32).u32((10 * PT) as u32).u32(0);
    job.send(wire::OBJECT, w);
    let mut inner = Marks::default();
    let h = inner.text(0, 0, 2, &bx, b"F");
    inner.text(h, 0, 1, &r10, b"m");
    for index in 0..2 {
        let mut marks = Marks::default();
        marks.text(0, 10 * PT, 1, &r10, b"a");
        marks.form(10 * PT, 20 * PT, 1, &inner);
        job.page(index, &marks, None);
    }
    job
}

/// The 1.1 jobs and the MD5 of the PDF the NTPF 1.1 backend gives.
pub(crate) fn corpus() -> Vec<(&'static str, Job, &'static str)> {
    let mut jobs = Vec::new();
    let mut job = fonts_job(1, false, |_| Vec::new());
    job.render(0, 0, 2);
    jobs.push(("fonts", job, "56553b6b6f75affdadb33a23e5e64057"));
    let mut job = fonts_job(1, false, |_| Vec::new());
    job.render(0, 1, 2);
    jobs.push(("fonts-range", job, "7f1cde6e75c837b0821a4cde402b5bd6"));
    let mut job = fonts_job(1, false, |_| Vec::new());
    job.render(1, 0, 2);
    jobs.push(("fonts-mode1", job, "e00f84b28fce48618e3e98faea3e0a0f"));
    let mut job = fonts_job(1, true, |id| vec![if id == 3 { 6 } else { 5 }]);
    job.render(0, 0, 2);
    jobs.push(("fonts-numbered", job, "ffe35b51b6e7ffe08ef1fc00df1c086f"));
    let mut job = encoded_job(1);
    job.render(0, 0, 1);
    jobs.push(("encoded", job, "e404076c85f0b618315feae1f5b9ae7a"));
    let mut job = form_job(1, |_| Vec::new());
    job.render(0, 0, 2);
    jobs.push(("form", job, "bb16a29b1727dc18870e98f12ab61f66"));
    jobs.push(("image-numbered", doc_same_page(1), "3d3ce802d68258c552b92b5cd05e5cd0"));
    jobs
}

#[test]
#[ignore = "needs TeX Live"]
fn the_1_1_corpus_is_unchanged() {
    let mut failures = Vec::new();
    for (name, job, expected) in corpus() {
        job.record(name);
        let pdf = job.pdf();
        let got = md5_hex(&pdf);
        if got != expected {
            failures.push(format!("{name}: {got}"));
        }
    }
    assert!(failures.is_empty(), "changed: {failures:#?}");
}

// NTPF 1.3.

/// The pdfTeX run of a fixture in tests/fixtures/ntpf12 (make.py).
pub(crate) fn expected(name: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ntpf12/");
    std::fs::read_to_string(format!("{path}{name}.expected")).unwrap()
}

/// A content stream's text operators, with positions left out: `Tf /Fn
/// size`, `Td`, `Tm a` (the horizontal scale), `TJ` and its glyphs and
/// numbers, `BT`, `ET`.
pub(crate) fn ops(stream: &str) -> Vec<String> {
    let mut ops = Vec::new();
    let mut operands: Vec<String> = Vec::new();
    let bytes = stream.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => {
                let mut items = vec!["TJ".to_owned()];
                i += 1;
                while bytes[i] != b']' {
                    match bytes[i] {
                        b'(' => {
                            i += 1;
                            while bytes[i] != b')' {
                                items.push((bytes[i] as char).to_string());
                                i += 1;
                            }
                            i += 1;
                        }
                        b'<' => {
                            i += 1;
                            while bytes[i] != b'>' {
                                let code = u8::from_str_radix(&stream[i..i + 2], 16).unwrap();
                                items.push((code as char).to_string());
                                i += 2;
                            }
                            i += 1;
                        }
                        _ => {
                            let start = i;
                            while !matches!(bytes[i], b'(' | b'<' | b']') {
                                i += 1;
                            }
                            items.push(stream[start..i].trim().to_owned());
                        }
                    }
                }
                assert_eq!(&stream[i..i + 3], "]TJ");
                i += 3;
                ops.push(items.join(" "));
            }
            byte if byte.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'[' {
                    i += 1;
                }
                let word = &stream[start..i];
                match word {
                    "Tf" => ops.push(format!("Tf {} {}", operands[0], operands[1])),
                    "Td" | "BT" | "ET" => ops.push(word.to_owned()),
                    "Tm" => ops.push(format!("Tm {:.3}", operands[0].parse::<f64>().unwrap())),
                    _ => {
                        operands.push(word.to_owned());
                        continue;
                    }
                }
                operands.clear();
            }
        }
    }
    ops
}

/// The first content stream of a pdfTeX fixture's expected objects.
fn expected_streams(name: &str) -> Vec<String> {
    let text = expected(name);
    content_streams(&text).iter().map(|stream| stream.to_string()).collect()
}

/// The /Font entries' names of every resources dictionary, in order.
pub(crate) fn font_resource_names(pdf: &str) -> Vec<Vec<String>> {
    pdf.split("/Font <<")
        .skip(1)
        .map(|rest| {
            let entries = &rest[..rest.find(">>").unwrap()];
            entries.split_whitespace().filter(|word| word.starts_with("/F")).map(str::to_owned).collect()
        })
        .collect()
}

/// 1.3 TYPE1 trailing fields: no \pdfnobuiltintounicode, no font file.
pub(crate) const TYPE1_12: &[u8] = &[0, 0];

#[test]
#[ignore = "needs TeX Live"]
fn names_and_copied_fonts_as_pdftex() {
    let r10 = tfm("cmr10", None);
    let r12 = tfm("cmr10", Some(12 * PT));
    let bx = tfm("cmbx10", None);
    let mut job = Job::new(3);
    job.blob(1, &need("cmr10.pfb")).blob(2, &need("cmbx10.pfb"));
    job.settings(Settings::default());
    // names.tex: \a, \b, \c and the copy \x are fonts 1 to 4; \b and \x
    // share \a's dictionary.
    job.font(1, &r10, &[0, 1]).font(2, &r12, &[0, 1]).font(3, &bx, &[0, 3]).font(4, &r10, &[0, 1]);
    for (font, program) in [(1, 1), (2, 1), (3, 2), (4, 1)] {
        job.type1(font, program, None, None, false, TYPE1_12);
    }
    let mut marks = Marks::default();
    let mut h = 0;
    for (font, metrics, code) in [(1, &r10, b'A'), (2, &r12, b'B'), (3, &bx, b'C'), (1, &r10, b'D'), (4, &r10, b'E'), (1, &r10, b'F'), (4, &r10, b'G')] {
        h = marks.text(h, 10 * PT, font, metrics, &[code]);
    }
    job.page(0, &marks, None).render(0, 0, 1);
    job.record("names");
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    let got: Vec<_> = content_streams(&pdf).iter().map(|stream| ops(stream)).collect();
    let want: Vec<_> = expected_streams("names").iter().map(|stream| ops(stream)).collect();
    assert_eq!(got, want);
    assert_eq!(font_resource_names(&pdf), font_resource_names(&expected("names")));
}

#[test]
#[ignore = "needs TeX Live"]
fn page_fonts_are_listed_in_the_order_first_used() {
    let r10 = tfm("cmr10", None);
    let bx = tfm("cmbx10", None);
    let ti = tfm("cmti10", None);
    let mut job = Job::new(3);
    job.blob(1, &need("cmr10.pfb")).blob(2, &need("cmbx10.pfb")).blob(3, &need("cmti10.pfb"));
    job.settings(Settings::default());
    job.font(1, &r10, &[0, 1]).font(2, &bx, &[0, 2]).font(3, &ti, &[0, 3]);
    for font in 1..=3 {
        job.type1(font, font, None, None, false, TYPE1_12);
    }
    let mut marks = Marks::default();
    let h = marks.text(0, 10 * PT, 2, &bx, b"C");
    let h = marks.text(h, 10 * PT, 3, &ti, b"D");
    marks.text(h, 10 * PT, 1, &r10, b"A");
    job.page(0, &marks, None);
    let mut marks = Marks::default();
    let h = marks.text(0, 10 * PT, 1, &r10, b"A");
    marks.text(h, 10 * PT, 3, &ti, b"D");
    job.page(1, &marks, None).render(0, 0, 2);
    job.record("order");
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    assert_eq!(font_resource_names(&pdf), font_resource_names(&expected("order")));
    let got: Vec<_> = content_streams(&pdf).iter().map(|stream| ops(stream)).collect();
    let want: Vec<_> = expected_streams("order").iter().map(|stream| ops(stream)).collect();
    assert_eq!(got, want);
}

/// expand.tex's three lines: AVAV\kern1pt W at +20, AVAV not expanded,
/// and the first again. The kern of AV is cmr10's, −72819sp.
pub(crate) fn expand_job(minor: u16) -> Job {
    let r10 = tfm("cmr10", None);
    let mut job = Job::new(minor);
    job.blob(1, &need("cmr10.pfb"));
    job.settings(Settings::default());
    job.font(1, &r10, &[0, 1]);
    let mut w = Writer::default();
    w.u32(2).u32(1).u32(20);
    job.send(wire::FONT_EXPAND, w);
    job.type1(1, 1, None, None, false, TYPE1_12);
    let expanded = r10.expanded(20);
    let kern = -72_819;
    let mut marks = Marks::default();
    for (v, font, metrics) in [(10 * PT, 2, &expanded), (22 * PT, 1, &r10), (34 * PT, 2, &expanded)] {
        let mut h = 0;
        for (index, &code) in b"AVAV".iter().enumerate() {
            marks.glyph(h, v, font, code);
            h += metrics.glyph(code).unwrap().width + if index < 3 { kern } else { 0 };
        }
        if font == 2 {
            marks.glyph(h + PT, v, font, b'W');
        }
    }
    job.page(0, &marks, None);
    job
}

#[test]
#[ignore = "needs TeX Live"]
fn expanded_glyphs_scale_the_text_matrix() {
    let mut job = expand_job(3);
    job.render(0, 0, 1);
    job.record("expand");
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    let got: Vec<_> = content_streams(&pdf).iter().map(|stream| ops(stream)).collect();
    let want: Vec<_> = expected_streams("expand").iter().map(|stream| ops(stream)).collect();
    assert_eq!(got, want);
    // One dictionary, the base font's, with its widths.
    assert_eq!(font_resource_names(&pdf), [["/F1"]]);
    assert!(pdf.contains("/Widths [750.0 708.3 "), "{pdf}");
    // Mode 1 writes them the same way.
    let mut job = expand_job(3);
    job.render(1, 0, 1);
    let mode1 = String::from_utf8_lossy(&job.pdf()).into_owned();
    assert_eq!(content_streams(&mode1).iter().map(|stream| ops(stream)).collect::<Vec<_>>(), want);
}

#[test]
fn a_1_3_message_needs_a_1_3_hello() {
    let mut job = Job::new(2);
    let mut w = Writer::default();
    w.u32(2).u32(1).u32(20);
    job.send(wire::FONT_EXPAND, w);
    let replies = job.run();
    assert!(matches!(&replies[..], [Err((14, fields))] if fields[0].contains("needs NTPF 1.3")), "{replies:?}");
}

/// A dictionary entry's value as text: an array whole (spaces single),
/// else one token. None without the key.
pub(crate) fn entry(object: &str, key: &str) -> Option<String> {
    let at = object.find(&format!("/{key}"))? + key.len() + 1;
    let rest = object[at..].trim_start();
    if !rest.is_empty() && !rest.starts_with(['[', '/', '(', '<']) && !rest.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') {
        return None; // a longer key, as /FontFile for /Font
    }
    Some(if rest.starts_with('[') {
        rest[..=rest.find(']').unwrap()].split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        let end = rest[1..].find(|c: char| c.is_whitespace() || c == '/' || c == '>').map_or(rest.len(), |end| end + 1);
        rest[..end].to_owned()
    })
}

/// The objects of a PDF (or an .expected file) as (number, text).
pub(crate) fn objects(pdf: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut rest = pdf;
    while let Some(at) = rest.find(" 0 obj\n") {
        let head = &rest[..at];
        let number = head[head.rfind(|c: char| !c.is_ascii_digit()).map_or(0, |start| start + 1)..].parse().unwrap_or(0);
        let body = &rest[at + 7..];
        let end = body.find("endobj").unwrap_or(body.len());
        let end = body[..end].find("\n0 obj\n").unwrap_or(end);
        // An .expected file has no endobj: stop at the next object.
        let next = body.find(" 0 obj\n").map(|next| body[..next].rfind('\n').unwrap_or(next)).unwrap_or(body.len());
        out.push((number, body[..end.min(next)].to_owned()));
        rest = &body[end.min(next)..];
    }
    out
}

/// Each font dictionary by its /BaseFont: the dictionary and its
/// descriptor's text.
pub(crate) fn fonts_by_name(pdf: &str) -> std::collections::BTreeMap<String, (String, String)> {
    let objects = objects(pdf);
    let find = |number: usize| objects.iter().find(|(n, _)| *n == number).map(|(_, text)| text.clone()).unwrap_or_default();
    objects
        .iter()
        .filter(|(_, text)| text.contains("/Type /Font") && !text.contains("/Type /FontDescriptor"))
        .map(|(_, text)| {
            let descriptor: usize = entry(text, "FontDescriptor").unwrap().parse().unwrap();
            (entry(text, "BaseFont").unwrap(), (text.clone(), find(descriptor)))
        })
        .collect()
}

/// A /Widths array's numbers, inline or by reference.
fn widths(pdf: &str, dict: &str) -> Vec<f64> {
    let value = entry(dict, "Widths").unwrap();
    let array = if value.starts_with('[') {
        value
    } else {
        let number: usize = value.parse().unwrap();
        objects(pdf).into_iter().find(|(n, _)| *n == number).unwrap().1
    };
    array.trim().trim_start_matches('[').trim_end_matches(']').split_whitespace().map(|word| word.parse().unwrap()).collect()
}

/// nonembedded.tex: Times with 8r.enc, Helvetica, cmr10 as Foo-Bar,
/// cmbx10 as CMBX10 with flags 4; none with a font file.
fn named_job(gen_to_unicode: bool, no_tounicode: bool) -> Job {
    let fonts = [("ptmr8r", "Times-Roman", None, true), ("phvr8r", "Helvetica", None, false), ("cmr10", "Foo-Bar", None, false), ("cmbx10", "CMBX10", Some(4), false)];
    let mut job = Job::new(3);
    job.blob(1, &need("8r.enc")).blob(3, &need("texglyphlist.txt")).blob(4, &need("pdfglyphlist.txt")).blob(5, &need("glyphlist.txt"));
    job.settings(Settings { gen_to_unicode, glyph_lists: &[3, 4, 5], ..Settings::default() });
    let mut marks = Marks::default();
    let mut h = 0;
    for (index, (tfm_name, ps_name, flags, encoded)) in fonts.into_iter().enumerate() {
        let id = index as u32 + 1;
        let metrics = tfm(tfm_name, None);
        job.font(id, &metrics, &[0, id]);
        let mut w = Writer::default();
        w.u32(id).bytes(ps_name.as_bytes());
        match flags {
            Some(flags) => w.u8(1).u32(flags),
            None => w.u8(0),
        };
        if encoded { w.u8(1).u32(1) } else { w.u8(0) };
        w.u8(1).bytes(tfm_name.as_bytes()).u8(u8::from(no_tounicode));
        job.send(wire::TYPE1_NAMED, w);
        h = marks.text(h, 10 * PT, id, &metrics, b"AB.");
    }
    job.page(0, &marks, None).render(0, 0, 1);
    job
}

#[test]
#[ignore = "needs TeX Live"]
fn fonts_without_a_program_as_pdftex() {
    let job = named_job(false, false);
    job.record("nonembedded");
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    let expected_text = expected("nonembedded");
    let want = fonts_by_name(&expected_text);
    let got = fonts_by_name(&pdf);
    assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>());
    for (name, (dict, descriptor)) in &want {
        let (got_dict, got_descriptor) = &got[name];
        for key in ["Flags", "FontBBox", "Ascent", "CapHeight", "Descent", "ItalicAngle", "StemV", "XHeight", "FontName"] {
            assert_eq!(entry(got_descriptor, key), entry(descriptor, key), "{name} /{key}");
        }
        for key in ["FontFile", "CharSet"] {
            assert_eq!(entry(got_descriptor, key), None, "{name} /{key}");
        }
        for key in ["FirstChar", "LastChar"] {
            assert_eq!(entry(got_dict, key), entry(dict, key), "{name} /{key}");
        }
        assert_eq!(entry(got_dict, "Encoding").is_some(), entry(dict, "Encoding").is_some(), "{name} /Encoding");
        assert_eq!(widths(&pdf, got_dict), widths(&expected_text, dict), "{name} /Widths");
        assert!(!got_dict.contains("/ToUnicode"));
    }
    assert!(got["/Times-Roman"].0.contains("/Differences [46 /period 65 /A 66 /B ]"), "{:?}", got["/Times-Roman"]);
}

#[test]
#[ignore = "needs TeX Live"]
fn gentounicode_needs_the_glyph_names_of_a_font_without_a_program() {
    // tounicode.tex: pdfTeX stops with a fatal error.
    assert!(expected("tounicode").starts_with("!pdfTeX error"));
    let replies = named_job(true, false).run();
    assert!(matches!(&replies[..], [Err((16, fields))] if fields == &["Helvetica"]), "{replies:?}");
    // tounicode-off.tex: \pdfnobuiltintounicode lets it through.
    let pdf = String::from_utf8_lossy(&named_job(true, true).pdf()).into_owned();
    assert!(!pdf.contains("/ToUnicode"));
}

// NTPF 1.3: included pages' fonts and the document's.

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ntpf12").join(name)).unwrap()
}

/// A probe the job writes at once: `(probe)`.
pub(crate) fn probe(job: &mut Job, number: u32) {
    let mut w = Writer::default();
    w.u32(number).u8(1).u8(1).bytes(b"(probe)").u8(0).bytes(b"");
    job.send(wire::OBJECT, w);
}

/// OBJECT 3 of page 1 of `blob`, CMR10 and CMBX10 found in the map as
/// cmr10.pfb (blob 1) and cmbx10.pfb (blob 2); `numbers` its 1.1 list,
/// `fonts` (1.3) its replaced fonts' numbers.
pub(crate) fn included(job: &mut Job, number: u32, blob: u32, names: &[&str], numbers: Option<&[u32]>, fonts: Option<&[[u32; 5]]>) {
    let mut w = Writer::default();
    let size = 6_578_176; // 100bp
    w.u32(number).u8(3).bytes(b"").u32(number).u32(size).u32(size).u32(0);
    w.bytes(b"included.pdf").u32(blob).u32(1).u8(0).u32(0).u8(0);
    w.u32(names.len() as u32);
    for name in names {
        w.bytes(name.as_bytes()).u8(1);
        let bold = name.ends_with("CMBX10");
        w.bytes(if bold { b"CMBX10" } else { b"CMR10" }).u32(if bold { 2 } else { 1 }).u8(0).u8(1);
    }
    if let Some(numbers) = numbers {
        w.u32(numbers.len() as u32);
        for number in numbers {
            w.u32(*number);
        }
    }
    if let Some(fonts) = fonts {
        w.u32(fonts.len() as u32);
        for font in fonts {
            for number in font {
                w.u32(*number);
            }
        }
    }
    job.send(wire::OBJECT, w);
}

/// TYPE1's 1.3 fields: no \pdfnobuiltintounicode, the map's file name.
pub(crate) fn type1_file(file: &str) -> Vec<u8> {
    let mut w = Writer::default();
    w.u8(0).u8(1).bytes(file.as_bytes());
    w.out
}

pub(crate) fn font_file_objects(job: &mut Job, file: &str, descriptor: u32, name: u32) {
    let mut w = Writer::default();
    w.bytes(file.as_bytes()).u32(descriptor).u32(name);
    job.send(wire::FONT_FILE_OBJECTS, w);
}

/// doc-same-page: `\x A` and one.pdf on one page (measured with
/// pdfTeX of TeX Live 2026): 1 image, 2 probe, 3 resources, 4 page,
/// 5 contents, 6 cmr10's dictionary, 7 pages, 8..=14 the image's
/// objects, 15 probe.
fn doc_same_page(minor: u16) -> Job {
    let r10 = tfm("cmr10", None);
    let mut job = Job::new(minor);
    job.blob(1, &need("cmr10.pfb")).blob(2, &need("cmbx10.pfb")).blob(3, &fixture("one.pdf"));
    job.settings(Settings { numbering: Some((15, None)), ..Settings::default() });
    if minor >= 3 {
        job.font(1, &r10, &[6, 1]);
        job.type1(1, 1, None, None, false, &type1_file("cmr10.pfb"));
        font_file_objects(&mut job, "cmr10.pfb", 9, 14);
        included(&mut job, 1, 3, &["ABCDEF+CMR10"], Some(&[8, 12, 13]), Some(&[[7, 11, 10, 9, 14]]));
    } else {
        job.font(1, &r10, &[6]);
        job.type1(1, 1, None, None, false, &[0]);
        included(&mut job, 1, 3, &["ABCDEF+CMR10"], Some(&[8, 9, 10, 11, 12, 13, 14]), None);
    }
    probe(&mut job, 2);
    probe(&mut job, 15);
    job.page_object(4, 1);
    let mut marks = Marks::default();
    let h = marks.text(0, 10 * PT, 1, &r10, b"A");
    marks.image(h, 10 * PT, 1, 6_578_176, 6_578_176);
    job.page(0, &marks, Some((3, 5, Some(7))));
    job.render(0, 0, 1);
    job
}

/// A font dictionary's /FontDescriptor, /Encoding and /BaseFont numbers
/// (0 when direct or absent).
pub(crate) fn font_refs(pdf: &str, dict: usize) -> [usize; 3] {
    let text = object_text(pdf, dict).split_whitespace().collect::<Vec<_>>().join(" ");
    ["/FontDescriptor", "/Encoding", "/BaseFont"].map(|key| {
        text.split(&format!("{key} ")).nth(1).and_then(|rest| {
            let words: Vec<&str> = rest.split(' ').take(3).collect();
            (words.len() == 3 && words[2].starts_with('R')).then(|| words[0].parse().ok()).flatten()
        })
        .unwrap_or(0)
    })
}

#[test]
#[ignore = "needs TeX Live"]
fn included_fonts_take_the_numbers_the_job_gives() {
    let pdf = String::from_utf8_lossy(&doc_same_page(3).pdf()).into_owned();
    // image=1 source=7 dict=11 descriptor=9 encoding=10 basefont=14;
    // document dict=6 descriptor=9.
    assert_eq!(font_refs(&pdf, 11), [9, 10, 14]);
    assert_eq!(font_refs(&pdf, 6)[0], 9, "{}", object_text(&pdf, 6));
    let descriptor = object_text(&pdf, 9);
    let name = object_text(&pdf, 14).split_whitespace().nth(3).unwrap().to_owned();
    assert!(descriptor.contains(&format!("/FontName {name}")), "{descriptor}");
    assert!(object_text(&pdf, 6).contains(&format!("/BaseFont {name}")), "{}", object_text(&pdf, 6));
    assert_eq!(name, "/GBZLEI+CMR10");
    assert!(descriptor.contains("/CharSet (/A)"), "{descriptor}");
    assert_eq!(pdf.matches("/Type /FontDescriptor").count(), 1);
}

/// share: twofonts.pdf on page 1, one.pdf and direct.pdf on page 2,
/// direct.pdf on page 3: one descriptor per font file.
fn share() -> Job {
    let mut job = Job::new(3);
    job.blob(1, &need("cmr10.pfb")).blob(2, &need("cmbx10.pfb"));
    job.blob(3, &fixture("twofonts.pdf")).blob(4, &fixture("one.pdf")).blob(5, &fixture("direct.pdf"));
    job.settings(Settings { numbering: Some((37, None)), ..Settings::default() });
    font_file_objects(&mut job, "cmr10.pfb", 9, 18);
    font_file_objects(&mut job, "cmbx10.pfb", 14, 21);
    included(&mut job, 1, 3, &["AAAAAA+CMR10", "BBBBBB+CMR10", "CMBX10"], Some(&[17, 19, 20]), Some(&[
        [5, 11, 10, 9, 18],
        [6, 13, 12, 9, 18],
        [7, 16, 15, 14, 21],
    ]));
    included(&mut job, 2, 4, &["ABCDEF+CMR10"], Some(&[26, 29, 30]), Some(&[[7, 28, 27, 9, 18]]));
    included(&mut job, 3, 5, &["ABCDEF+CMR10"], Some(&[]), Some(&[[5, 32, 31, 9, 18]]));
    for number in [4, 22, 33, 37] {
        probe(&mut job, number);
    }
    let size = 6_578_176;
    for (index, (page, numbers, images)) in
        [(6, (5, 7, Some(8)), &[1][..]), (24, (23, 25, None), &[2, 3][..]), (35, (34, 36, None), &[3][..])].into_iter().enumerate()
    {
        job.page_object(page, index as i32 + 1);
        let mut marks = Marks::default();
        for (n, image) in images.iter().enumerate() {
            marks.image(n as i32 * size, 10 * PT, *image, size, size);
        }
        job.page(index as u32, &marks, Some(numbers));
    }
    job.render(0, 0, 3);
    job
}

#[test]
#[ignore = "needs TeX Live"]
fn included_fonts_of_one_file_share_a_descriptor() {
    let pdf = String::from_utf8_lossy(&share().pdf()).into_owned();
    for (dict, refs) in [(11, [9, 10, 18]), (13, [9, 12, 18]), (16, [14, 15, 21]), (28, [9, 27, 18])] {
        assert_eq!(font_refs(&pdf, dict), refs, "{}", object_text(&pdf, dict));
    }
    // direct.pdf's font keeps its own /Encoding here, and 31 is free.
    let [descriptor, _, name] = font_refs(&pdf, 32);
    assert_eq!([descriptor, name], [9, 18]);
    assert_eq!(pdf.matches("/Type /FontDescriptor").count(), 2);
    for (descriptor, name, expected) in [(9, 18, "/YHUNPG+CMR10"), (14, 21, "/REQGIH+CMBX10")] {
        let name = object_text(&pdf, name).split_whitespace().nth(3).unwrap().to_owned();
        assert_eq!(name, expected);
        assert!(object_text(&pdf, descriptor).contains(&format!("/FontName {name}")));
        assert!(object_text(&pdf, descriptor).contains("/CharSet ()"), "{}", object_text(&pdf, descriptor));
    }
}

/// doc-before: `\x A` on page 1, one.pdf on page 2: the
/// document's font takes the descriptor the later image numbers.
#[test]
#[ignore = "needs TeX Live"]
fn a_document_font_shares_the_descriptor_of_a_later_image() {
    let r10 = tfm("cmr10", None);
    let mut job = Job::new(3);
    job.blob(1, &need("cmr10.pfb")).blob(3, &fixture("one.pdf"));
    job.settings(Settings { numbering: Some((19, None)), ..Settings::default() });
    job.font(1, &r10, &[6, 1]);
    job.type1(1, 1, None, None, false, &type1_file("cmr10.pfb"));
    font_file_objects(&mut job, "cmr10.pfb", 13, 18);
    included(&mut job, 1, 3, &["ABCDEF+CMR10"], Some(&[12, 16, 17]), Some(&[[7, 15, 14, 13, 18]]));
    for number in [2, 8, 19] {
        probe(&mut job, number);
    }
    job.page_object(4, 1).page_object(10, 2);
    let mut marks = Marks::default();
    marks.text(0, 10 * PT, 1, &r10, b"A");
    job.page(0, &marks, Some((3, 5, Some(7))));
    let mut marks = Marks::default();
    marks.image(0, 10 * PT, 1, 6_578_176, 6_578_176);
    job.page(1, &marks, Some((9, 11, None)));
    job.render(0, 0, 2);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    assert_eq!(font_refs(&pdf, 15), [13, 14, 18]);
    assert_eq!(font_refs(&pdf, 6)[0], 13);
    assert_eq!(pdf.matches("/Type /FontDescriptor").count(), 1);
    let name = object_text(&pdf, 18).split_whitespace().nth(3).unwrap().to_owned();
    assert_eq!(name, "/GBZLEI+CMR10");
    assert!(object_text(&pdf, 6).contains(&format!("/BaseFont {name}")));
    assert!(object_text(&pdf, 13).contains("/CharSet (/A)"));
}

// NTPF 1.3: outlines' actions and titles (fixture ntpf13/outline.tex).

fn direct(job: &mut Job, number: u32, body: impl FnOnce(&mut Writer)) {
    let mut w = Writer::default();
    w.u32(number).u8(5);
    body(&mut w);
    job.send(wire::OBJECT, w);
}

#[test]
fn actions_and_titles_are_written_as_pdftex_writes_them() {
    let mut job = Job::new(3);
    job.settings(Settings::default());
    // goto name{sec}; goto num 3; goto page 1 {/Fit}; user; goto file
    // name newwindow; goto file page 2 {/FitH 3} nonewwindow.
    direct(&mut job, 1, |w| {
        w.u8(1).u8(1).u8(0).u8(1).bytes(b"sec").u8(0);
    });
    direct(&mut job, 2, |w| {
        w.u8(1).u8(1).u8(0).u8(0).u32(3).u8(0);
    });
    direct(&mut job, 3, |w| {
        w.u8(1).u8(2).u8(0).u32(1).bytes(b"/Fit").u8(0);
    });
    direct(&mut job, 4, |w| {
        w.u8(1).u8(0).bytes(b"<< /S /URI /URI (http://x) >>");
    });
    direct(&mut job, 5, |w| {
        w.u8(1).u8(1).u8(1).bytes(b"f.pdf").u8(1).bytes(b"x").u8(1);
    });
    direct(&mut job, 6, |w| {
        w.u8(1).u8(2).u8(1).bytes(b"f.pdf").u32(2).bytes(b"/FitH 3").u8(2);
    });
    for (number, title) in [(7, &b"Intro (a) \\\\ b"[..]), (8, b"(already)"), (9, b"<FEFF0041>"), (10, b"Sp)ace")] {
        direct(&mut job, number, |w| {
            w.u8(0).bytes(title);
        });
    }
    let mut w = Writer::default();
    w.u32(11).u8(8).u8(0).u32(3);
    job.send(wire::OBJECT, w);
    job.page_object(12, 1);
    job.page(0, &Marks::default(), None);
    job.render(0, 0, 1);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    let want = [
        (1, "<< /S /GoTo /D (sec) >>"),
        (2, "<< /S /GoTo /D 11 0 R >>"),
        (3, "<< /S /GoTo /D [12 0 R /Fit] >>"),
        (4, "<< /S /URI /URI (http://x) >>"),
        (5, "<< /F (f.pdf) /NewWindow true /S /GoToR /D (x) >>"),
        (6, "<< /F (f.pdf) /NewWindow false /S /GoToR /D [1 /FitH 3] >>"),
        (7, "(Intro (a) \\\\ b)"),
        (8, "(already)"),
        (9, "<FEFF0041>"),
        (10, "(Sp)ace)"),
    ];
    for (number, text) in want {
        let got = object_text(&pdf, number);
        let got = got.split_once("obj\n").unwrap().1.trim_end();
        assert_eq!(got, text, "object {number}");
    }
}

// NTPF 1.3: forms with their own marks (fixture ntpf13/forms.tex).

fn form_object(job: &mut Job, number: u32, index: i32, immediate: bool, marks: &Marks) {
    let mut w = Writer::default();
    w.u32(number).u8(4).u32(0).bytes(b"").bytes(b"").u32(index as u32);
    w.u32((10 * PT) as u32).u32((7 * PT) as u32).u32(0);
    w.u32(0).u8(u8::from(immediate)).u32(marks.count);
    w.out.extend_from_slice(&marks.out.out);
    job.send(wire::OBJECT, w);
}

#[test]
#[ignore = "needs TeX Live"]
fn forms_are_written_when_shown_or_immediate() {
    let r10 = tfm("cmr10", None);
    let mut job = Job::new(3);
    job.blob(1, &need("cmr10.pfb"));
    job.settings(Settings::default());
    job.font(1, &r10, &[0, 1]);
    job.type1(1, 1, None, None, false, TYPE1_12);
    // 1 unused; 2 immediate, shown by 3; 3 shown by the page; 4
    // immediate and shown by nothing.
    let glyph = |code: u8| {
        let mut marks = Marks::default();
        marks.text(0, 7 * PT, 1, &r10, &[code]);
        marks
    };
    form_object(&mut job, 1, 1, false, &glyph(b'A'));
    form_object(&mut job, 2, 2, true, &glyph(b'B'));
    let mut third = glyph(b'C');
    third.form(5 * PT, 7 * PT, 2, &Marks::default());
    form_object(&mut job, 3, 3, false, &third);
    form_object(&mut job, 4, 4, true, &glyph(b'D'));
    job.page_object(5, 1);
    let mut marks = Marks::default();
    marks.form(0, 10 * PT, 3, &Marks::default());
    job.page(0, &marks, None);
    job.render(0, 0, 1);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    let forms: Vec<usize> = objects(&pdf).into_iter().filter(|(_, text)| text.contains("/Subtype /Form")).map(|(number, _)| number).collect();
    assert_eq!(forms.iter().copied().collect::<std::collections::BTreeSet<_>>(), [2, 3, 4].into());
    assert!(object_text(&pdf, 3).contains("/Fm2 2 0 R"), "{}", object_text(&pdf, 3));
    let streams = pdf.matches("[<43>]TJ").count() + pdf.matches("[<44>]TJ").count() + pdf.matches("[<42>]TJ").count();
    assert_eq!(streams, 3, "{pdf}");
    assert!(!pdf.contains("[<41>]TJ"));
}

/// The main line's 1.2 engine: HELLO 1.2, 1.1 payloads, RENDER's range
/// glyphs flag. Its PDFs are the 1.1 corpus's, but for a range of pages,
/// whose fonts then hold only the range's glyphs.
#[test]
#[ignore = "needs TeX Live"]
fn a_1_2_job_gives_the_1_1_bytes() {
    let mut failures = Vec::new();
    for (name, mut job, expected) in corpus() {
        for (kind, payload) in &mut job.messages {
            match *kind {
                wire::HELLO => payload[6..8].copy_from_slice(&2u16.to_le_bytes()),
                wire::RENDER => payload.push(1),
                _ => {}
            }
        }
        let pdf = job.pdf();
        let got = md5_hex(&pdf);
        if name == "fonts-range" {
            let whole = corpus().into_iter().find(|(other, ..)| *other == name).unwrap().1.pdf();
            if got == expected || pdf.len() >= whole.len() {
                failures.push(format!("{name}: the range's subsets are not smaller"));
            }
        } else if got != expected {
            failures.push(format!("{name}: {got}"));
        }
    }
    assert!(failures.is_empty(), "changed: {failures:#?}");
}

/// A link broken over three lines (fixture ntpf13/link.tex): pdfTeX
/// numbers the first part at `\pdfstartlink` (2) and the others as the
/// page ships (8, 9), after the page's own 4, 5, 6 and the font's 7.
#[test]
fn every_part_of_a_link_takes_its_number() {
    for minor in [1, 2, 3] {
        link_parts(minor);
    }
}

fn link_parts(minor: u16) {
    let mut job = Job::new(minor);
    job.settings(Settings { numbering: Some((11, None)), ..Settings::default() });
    for number in [1, 3, 11] {
        probe(&mut job, number);
    }
    for number in [2, 8, 9] {
        let mut w = Writer::default();
        w.u32(number).u8(2);
        job.send(wire::OBJECT, w);
    }
    job.page_object(5, 1);
    let mut marks = Marks::default();
    for (index, number) in [2u32, 8, 9].into_iter().enumerate() {
        let top = (10 + 7 * index as i32) * PT;
        marks.count += 1;
        marks.out.u8(7).u8(1).u32(number).u32(0).u32(top as u32).u32((40 * PT) as u32).u32((top + 7 * PT) as u32);
        marks.out.u8(1).bytes(b"").u8(0).bytes(b"/A << /S /URI /URI (x) >>");
    }
    job.page(0, &marks, Some((4, 6, Some(10))));
    job.render(0, 0, 1);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    assert!(object_text(&pdf, 5).contains("/Annots [ 2 0 R 8 0 R 9 0 R ]"), "{}", object_text(&pdf, 5));
    for number in [2, 8, 9] {
        assert!(object_text(&pdf, number).contains("/Type /Annot"), "{}", object_text(&pdf, number));
    }
}

/// Bookmarks from structured OBJECT 5: A (13) with a child C (14), then
/// B (15); the open action is object 3.
#[test]
fn outlines_use_the_structured_actions_and_titles() {
    let mut job = Job::new(3);
    job.settings(Settings { outlines: (Some(3), 13), ..Settings::default() });
    direct(&mut job, 1, |w| {
        w.u8(1).u8(1).u8(0).u8(1).bytes(b"sec").u8(0);
    });
    direct(&mut job, 2, |w| {
        w.u8(1).u8(2).u8(0).u32(1).bytes(b"/Fit").u8(0);
    });
    direct(&mut job, 3, |w| {
        w.u8(1).u8(2).u8(0).u32(1).bytes(b"/Fit").u8(0);
    });
    for (number, title) in [(4, &b"A"[..]), (5, b"C"), (6, b"B")] {
        direct(&mut job, number, |w| {
            w.u8(0).bytes(title);
        });
    }
    let mut w = Writer::default();
    w.u32(7).u8(8).u8(1).bytes(b"sec");
    job.send(wire::OBJECT, w);
    job.page_object(8, 1);
    for number in 9..=12 {
        let mut w = Writer::default();
        w.u32(number).u8(1).u8(1).bytes(b"(x)").u8(0).bytes(b"");
        job.send(wire::OBJECT, w);
    }
    // action, title, count, attr, prev, next, first, last, parent.
    for (number, fields) in [(13, [1, 4, 1, 0, 15, 14, 14, 0]), (14, [2, 5, 0, 0, 0, 0, 0, 13]), (15, [2, 6, 0, 13, 0, 0, 0, 0])] {
        let mut w = Writer::default();
        w.u32(number).u8(6).u32(fields[0] as u32).u32(fields[1] as u32).u32(fields[2] as u32).bytes(b"");
        for field in &fields[3..] {
            w.u32(*field as u32);
        }
        job.send(wire::OBJECT, w);
    }
    job.page(0, &Marks::default(), None);
    job.render(0, 0, 1);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    let flat = |number: usize| object_text(&pdf, number).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat(1).ends_with("<< /S /GoTo /D (sec) >>"), "{}", flat(1));
    assert!(flat(3).ends_with("<< /S /GoTo /D [8 0 R /Fit] >>"), "{}", flat(3));
    assert!(flat(4).ends_with("obj (A)"), "{}", flat(4));
    assert!(flat(13).contains("/Title 4 0 R /A 1 0 R"), "{}", flat(13));
    assert!(flat(13).contains("/First 14 0 R") && flat(13).contains("/Next 15 0 R"), "{}", flat(13));
    assert!(flat(14).contains("/Title 5 0 R /A 2 0 R") && flat(14).contains("/Parent 13 0 R"), "{}", flat(14));
    assert!(flat(15).contains("/Prev 13 0 R"), "{}", flat(15));
    assert!(pdf.contains("/OpenAction 3 0 R"));
    assert!(pdf.contains("/Type /Outlines\n/First 13 0 R\n/Last 15 0 R\n/Count 3\n"), "the outlines' root");
}

/// A dimension as TeX prints it, back in sp.
fn printed_sp(text: &str) -> i32 {
    let (sign, text) = text.strip_prefix('-').map_or((1, text), |rest| (-1, rest));
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let mut a: i64 = 0;
    for digit in fraction.bytes().take(17).rev() {
        a = (a + i64::from(digit - b'0') * (1 << 17)) / 10;
    }
    sign * (whole.parse::<i32>().unwrap() * 65536 + ((a + 1) / 2) as i32)
}

/// expand-ship (fixture ntpf13/expand-ship.tex, its \showbox
/// and pdfTeX's content stream): an interword glue and a kern under an
/// expanded font's text matrix.
#[test]
#[ignore = "needs TeX Live"]
fn expand_ship_as_pdftex() {
    let r10 = tfm("cmr10", None);
    let expanded = r10.expanded(20);
    let mut job = Job::new(3);
    job.blob(1, &need("cmr10.pfb"));
    job.settings(Settings::default());
    job.font(1, &r10, &[0, 1]);
    let mut w = Writer::default();
    w.u32(2).u32(1).u32(20);
    job.send(wire::FONT_EXPAND, w);
    job.type1(1, 1, None, None, false, TYPE1_12);
    let width = |code: u8| expanded.glyph(code).unwrap().width;
    let line = printed_sp("44.1131");
    let glue = line - 8 * width(b'a');
    let mut marks = Marks::default();
    let (first, second) = (printed_sp("4.30554"), printed_sp("11.13885"));
    let mut h = 0;
    for index in 0..8 {
        marks.glyph(h, first, 2, b'a');
        h += width(b'a') + if index == 3 { glue } else { 0 };
    }
    let mut h = 0;
    for _ in 0..4 {
        marks.glyph(h, second, 2, b'a');
        h += width(b'a');
    }
    h += printed_sp("3.0");
    marks.glyph(h, second, 2, b'A');
    h += width(b'A') + printed_sp("-1.11113");
    marks.glyph(h, second, 2, b'V');
    job.page(0, &marks, None);
    job.render(0, 0, 1);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    let want = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ntpf13/expand-ship.content")).unwrap();
    let want = want.split_once("BT").map(|(_, rest)| format!("BT{rest}")).unwrap();
    assert!(ops(&want).iter().any(|op| op.contains("-325")) && ops(&want).iter().any(|op| op.contains("-294")), "{:?}", ops(&want));
    assert_eq!(content_streams(&pdf).iter().map(|stream| ops(stream)).collect::<Vec<_>>(), vec![ops(&want)]);
}

// NTPF 1.4: page groups, the alpha group and \pdfsuppressptexinfo.

/// SETTINGS' 1.4 fields: the banner, the producer.
fn settings14(banner: Option<&[u8]>, producer: &[u8]) -> Vec<u8> {
    let mut w = Writer::default();
    match banner {
        Some(banner) => w.u8(1).bytes(banner),
        None => w.u8(0),
    };
    w.bytes(producer);
    w.out
}

fn fixture14(name: &str) -> Vec<u8> {
    std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ntpf14").join(name)).unwrap()
}

/// OBJECT 3 with the 1.1 `parts`, no replaced fonts (1.3), then the 1.4
/// alpha group and suppress bits.
pub(crate) fn image14(job: &mut Job, number: u32, blob: u32, name: &str, parts: &[u32], alpha_group: u32, suppress: u8) {
    let mut w = Writer::default();
    let size = 6_578_176; // 100bp
    w.u32(number).u8(3).bytes(b"").u32(number).u32(size).u32(size).u32(0);
    w.bytes(name.as_bytes()).u32(blob).u32(1).u8(0).u32(0).u8(2).u32(0);
    w.u32(parts.len() as u32);
    for part in parts {
        w.u32(*part);
    }
    w.u32(0).u32(alpha_group).u8(suppress);
    job.send(wire::OBJECT, w);
}

/// PAGE with its 1.1 numbers, then the 1.4 page group and its image.
fn page14(job: &mut Job, index: u32, image: i32, numbers: (u32, u32, Option<u32>), group: (u32, u32)) {
    let mut marks = Marks::default();
    marks.image(0, 100 * PT, image, 6_578_176, 6_578_176);
    job.page(index, &marks, Some(numbers));
    job.messages.last_mut().unwrap().1.extend(group.0.to_le_bytes().into_iter().chain(group.1.to_le_bytes()));
}

/// g14.tex as pdfTeX of TeX Live 2026 numbers it: g.pdf (an /Info, a
/// direct page /Group) on page 1, a.png (RGBA) on page 2, g.pdf again with
/// \pdfsuppressptexinfo=14 on page 3. 1 image, 2 resources, 3 page,
/// 4 contents, 5 page 1's group, 6 pages, 7 the /Info copy; 8 the PNG,
/// 9 the alpha group, 10..=12 page 2, 13 the SMask; 14 the third image,
/// 15..=17 page 3, 18 its group. `third` gives the third image's parts
/// and suppress bits, `group` page 1's group.
fn groups_job(third: (&[u32], u8), group: (u32, u32), last: u32) -> Job {
    let mut job = Job::new(4);
    job.blob(3, &fixture14("g.pdf")).blob(4, &fixture14("a.png"));
    job.settings(Settings { numbering: Some((last, None)), ..Settings::default() });
    // 1.4: the banner, after the ID.
    job.messages.last_mut().unwrap().1.extend(settings14(Some(b"This is NovaTeX"), b"NovaTeX-3.0.0"));
    image14(&mut job, 1, 3, "./g.pdf", &[7, 5], 0, 0);
    image14(&mut job, 8, 4, "./a.png", &[13], 9, 0);
    image14(&mut job, 14, 3, "./g.pdf", third.0, 0, third.1);
    job.page_object(3, 1).page_object(11, 2).page_object(16, 3);
    page14(&mut job, 0, 1, (2, 4, Some(6)), group);
    page14(&mut job, 1, 8, (10, 12, None), (9, 0));
    page14(&mut job, 2, 14, (15, 17, None), (18, 14));
    job.render(0, 0, 3);
    job
}

#[test]
fn groups_and_ptex_keys_as_pdftex() {
    let pdf = String::from_utf8_lossy(&groups_job((&[18], 14), (5, 1), 18).pdf()).into_owned();
    let flat = |number: usize| object_text(&pdf, number).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat(1).contains("/FormType 1 /PTEX.FileName (./g.pdf) /PTEX.PageNumber 1 /PTEX.InfoDict 7 0 R /BBox"), "{}", flat(1));
    assert!(flat(1).contains("/Group 5 0 R"));
    assert!(flat(5).contains("/Type /Group") && flat(5).contains("/S /Transparency"), "{}", flat(5));
    assert!(flat(7).contains("/Producer (fixture)"));
    assert!(flat(3).contains("/Group 5 0 R"));
    // The alpha group: pdfTeX's text, right after the SMask.
    assert_eq!(object_text(&pdf, 9), "9 0 obj\n%PTEX Group needed for transparent pngs\n<</Type/Group /S/Transparency /CS/DeviceRGB /I true>>\n");
    assert!(pdf.find("\n13 0 obj").unwrap() < pdf.find("\n9 0 obj").unwrap());
    assert!(flat(11).contains("/Group 9 0 R"));
    // Suppressed: no /PTEX keys, no /Info copied; the group is its own.
    assert!(!flat(14).contains("PTEX"), "{}", flat(14));
    assert!(flat(14).contains("/Group 18 0 R") && flat(16).contains("/Group 18 0 R"));
    assert!(flat(18).contains("/Type /Group"));
    assert!(pdf.contains("/PTEX.Fullbanner (This is NovaTeX)\n>>"));
    // pdfTeX's numbers 1..=18, each written once.
    let numbers: Vec<usize> = objects(&pdf).into_iter().map(|(number, _)| number).filter(|number| *number <= 18).collect();
    assert_eq!(numbers.len(), 18, "{numbers:?}");
    assert_eq!(numbers.iter().collect::<std::collections::HashSet<_>>().len(), 18);
}

#[test]
fn one_file_is_copied_once_and_a_page_group_always_written() {
    // The third image keeps its /Info: the copy made for the first.
    let pdf = String::from_utf8_lossy(&groups_job((&[7, 18], 0), (5, 1), 18).pdf()).into_owned();
    let flat = |number: usize| object_text(&pdf, number).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat(14).contains("/PTEX.InfoDict 7 0 R /BBox"), "{}", flat(14));
    assert_eq!(pdf.matches("\n7 0 obj").count(), 1);
    // A page group the image's writing never took (an \immediate image
    // later shipped): the backend writes a copy of the page's /Group.
    let pdf = String::from_utf8_lossy(&groups_job((&[18], 14), (19, 1), 19).pdf()).into_owned();
    let flat = |number: usize| object_text(&pdf, number).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat(3).contains("/Group 19 0 R") && flat(19).contains("/Type /Group"), "{}", flat(19));
    // Pages 1 and 3 only: no image with an alpha channel written, no
    // page names the alpha group: its number is free.
    let mut job = groups_job((&[18], 14), (5, 1), 18);
    job.messages.pop();
    job.render(0, 0, 1);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    assert!(!pdf.contains("\n9 0 obj"));
}

#[test]
fn the_1_4_fields_are_checked() {
    let error = |job: &Job| match job.run().pop().unwrap() {
        Err((code, _)) => code,
        Ok(_) => 0,
    };
    assert_eq!(error(&groups_job((&[18], 14), (5, 1), 18)), 0);
    // An alpha group for a PDF image; a suppress bit other than 2, 4, 8.
    for (alpha, suppress) in [(9u32, 0u8), (0, 1)] {
        let mut job = groups_job((&[18], 14), (5, 1), 18);
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::OBJECT).unwrap();
        let object = &mut job.messages[at].1;
        let len = object.len();
        object[len - 5..len - 1].copy_from_slice(&alpha.to_le_bytes());
        object[len - 1] = suppress;
        assert_eq!(error(&job), crate::server::code::PROTOCOL);
    }
    // A producer or banner that cannot go unescaped in parentheses.
    for (banner, producer) in [(None, b"a)(b".as_slice()), (None, b"a\\b"), (Some(b"(".as_slice()), b"P"), (None, "é".as_bytes())] {
        let mut job = groups_job((&[18], 14), (5, 1), 18);
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        let settings = &mut job.messages[at].1;
        let tail = settings14(Some(b"This is NovaTeX"), b"NovaTeX-3.0.0").len();
        let len = settings.len();
        settings.truncate(len - tail);
        settings.extend(settings14(banner, producer));
        assert_eq!(error(&job), crate::server::code::PROTOCOL, "{banner:?} {producer:?}");
    }
    // A page group from an image that is not a PDF page with /Group.
    let mut job = groups_job((&[18], 14), (5, 1), 18);
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::PAGE).unwrap();
    let page = &mut job.messages[at].1;
    let len = page.len();
    page[len - 4..].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(error(&job), crate::server::code::PROTOCOL);
}

/// g6.tex as pdfTeX of TeX Live 2026 numbers it: a.png 1 (alpha group 2,
/// SMask 11) on page 1; g2.pdf (an indirect group whose /CS is indirect,
/// an ExtGState) immediate as 3, whose group takes the alpha group's 2
/// (/Info 4, ExtGState 5, /CS 6), on page 2, whose page group 15 pdfTeX
/// never writes; g2.pdf as `p(a)r.pdf` 16 (/Info 21, group 20, 22, 23) and
/// as `名.pdf` 24 (29, 28, 30, 31) on pages 3 and 4. Pages 8, 13, 18, 26.
fn g6_job(end: u32) -> Job {
    let mut job = Job::new(4);
    job.blob(3, &fixture14("g2.pdf")).blob(4, &fixture14("a.png"));
    job.settings(Settings { numbering: Some((31, None)), ..Settings::default() });
    job.messages.last_mut().unwrap().1.extend(settings14(None, b"NovaTeX-3.0.0"));
    image14(&mut job, 1, 4, "./a.png", &[11], 2, 0);
    image14(&mut job, 3, 3, "./g2.pdf", &[4, 2, 5, 6], 0, 0);
    image14(&mut job, 16, 3, "./p(a)r.pdf", &[21, 20, 22, 23], 0, 0);
    image14(&mut job, 24, 3, "./名.pdf", &[29, 28, 30, 31], 0, 0);
    job.page_object(8, 1).page_object(13, 2).page_object(18, 3).page_object(26, 4);
    page14(&mut job, 0, 1, (7, 9, Some(10)), (2, 0));
    page14(&mut job, 1, 3, (12, 14, None), (15, 3));
    page14(&mut job, 2, 16, (17, 19, None), (20, 16));
    page14(&mut job, 3, 24, (25, 27, None), (28, 24));
    job.render(0, 0, end);
    job
}

/// Every `/Group n 0 R` of a PDF names an object it has.
fn groups_resolve(pdf: &str) {
    for part in pdf.split("/Group ").skip(1) {
        let mut words = part.split_whitespace();
        let (Some(Ok(number)), Some("0"), Some(reference)) = (words.next().map(str::parse::<usize>), words.next(), words.next()) else { continue };
        if !reference.starts_with('R') {
            continue;
        }
        assert!(pdf.contains(&format!("\n{number} 0 obj\n")), "/Group {number} 0 R names nothing");
    }
}

#[test]
fn copies_follow_the_list_and_groups_resolve() {
    let pdf = String::from_utf8_lossy(&g6_job(4).pdf()).into_owned();
    let flat = |number: usize| object_text(&pdf, number).split_whitespace().collect::<Vec<_>>().join(" ");
    // The PDF image's group takes the alpha group's number: written once,
    // as that group.
    assert!(flat(3).contains("/PTEX.InfoDict 4 0 R") && flat(3).contains("/Group 2 0 R"), "{}", flat(3));
    assert!(flat(2).contains("/CS 6 0 R") && !pdf.contains("%PTEX Group"), "{}", flat(2));
    assert!(flat(4).contains("(fixture2)") && flat(5).contains("/CA 0.5") && flat(6).contains("/DeviceRGB"));
    // A page group the image's writing did not take: a copy.
    assert!(flat(13).contains("/Group 15 0 R") && flat(15).contains("/CS 6 0 R"), "{}", flat(15));
    // pdfTeX's file names, escaped as it escapes them; one file, two names:
    // copied twice.
    assert!(flat(16).contains("/PTEX.FileName (./p\\(a\\)r.pdf) /PTEX.PageNumber 1 /PTEX.InfoDict 21 0 R"), "{}", flat(16));
    assert!(flat(16).contains("/Group 20 0 R") && flat(20).contains("/CS 23 0 R") && flat(22).contains("/CA 0.5"));
    assert!(flat(24).contains("/PTEX.FileName (./\\345\\220\\215.pdf)") && flat(28).contains("/CS 31 0 R"), "{}", flat(24));
    let numbers: Vec<usize> = objects(&pdf).into_iter().map(|(number, _)| number).filter(|number| *number <= 31).collect();
    assert_eq!(numbers.len(), 31, "{numbers:?}");
    assert_eq!(numbers.iter().collect::<std::collections::HashSet<_>>().len(), 31);
    groups_resolve(&pdf);
    // Page 1 alone: the PDF image that took the alpha group's number is not
    // written, so the alpha group is.
    let pdf = String::from_utf8_lossy(&g6_job(1).pdf()).into_owned();
    assert!(pdf.contains("\n2 0 obj\n%PTEX Group needed for transparent pngs\n"));
    groups_resolve(&pdf);
}

/// info.dicts (pdfTeX of TeX Live 2026, `\pdfcompresslevel=0`),
/// with `@PRODUCER@` and `@BANNER@` for the producer and the banner.
#[test]
fn the_information_dictionary_as_pdftex() {
    let cases: [(&str, &[u8], bool, bool); 20] = [
        ("default", b"", false, true),
        ("replace-three", b"/Producer (Me) /Creator (You) /Trapped /True", false, true),
        ("producer-twice", b"/Producer (A)/Producer (B)", false, true),
        ("joined", b"/Trapped/False/Creator (b)", false, true),
        ("dates", b"/CreationDate (D:2000) /ModDate (D:2001) /Title (T)", false, true),
        ("creationdate-only", b"/CreationDate (x)", false, true),
        ("omitdate", b"", true, true),
        ("omitdate-moddate", b"/ModDate (m)", true, true),
        ("suppress-banner", b"", false, false),
        ("leading-space", b" /Producer (X) /Trapped/Unknown", false, true),
        ("in-string", b"/Author (/Producer)", false, true),
        ("no-slash", b"/Author (Producer)", false, true),
        ("prefix", b"/ProducerX (a)", false, true),
        ("lowercase", b"/producer (a)", false, true),
        ("hash-escape", b"/Producer#20 (a)", false, true),
        ("empty", b"", false, true),
        ("hyperref-default", b"/Author()/Title()/Subject()/Creator(LaTeX with hyperref)/Keywords()", false, true),
        ("hyperref-producer-creator", br"/Author()/Title()/Subject()/Creator(\376\377\000C\0001)/Producer(\376\377\000P\0001)/Keywords()", false, true),
        ("hyperref-empty", b"/Author()/Title()/Subject()/Creator()/Producer()/Keywords()", false, true),
        ("hyperref-trapped", br"/Author()/Title(\376\377\000T)/Subject()/Creator(LaTeX with hyperref)/Keywords()/Trapped/True", false, true),
    ];
    let expected = String::from_utf8(fixture14("info.dicts")).unwrap();
    for (name, info, omit_date, banner) in cases {
        let want = expected
            .split(&format!("--- {name}\n"))
            .nth(1)
            .unwrap_or_else(|| panic!("{name} missing"))
            .split("\n--- ")
            .next()
            .unwrap()
            .trim_end()
            .replace("@PRODUCER@", "NovaTeX-3.0.0")
            .replace("@BANNER@", "This is NovaTeX")
            .replace("D:20251217000000Z", "D:20261217120000Z");
        let mut job = Job::new(4);
        job.settings(Settings { numbering: Some((4, None)), info: (info, omit_date), ..Settings::default() });
        job.messages.last_mut().unwrap().1.extend(settings14(banner.then_some(b"This is NovaTeX".as_slice()), b"NovaTeX-3.0.0"));
        job.page_object(1, 1);
        job.page(0, &Marks::default(), Some((2, 3, Some(4))));
        job.messages.last_mut().unwrap().1.extend([0u8; 8]);
        job.render(0, 0, 1);
        let pdf = job.pdf();
        let pdf = String::from_utf8_lossy(&pdf);
        let info_number: usize = pdf.split("/Info ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        let got = object_text(&pdf, info_number);
        let got = got[got.find('\n').unwrap() + 1..].trim_end();
        assert_eq!(got, want, "{name}");
    }
}

/// SETTINGS' `last` 0 is a job that numbers nothing, at every minor
/// (1.4.1): a XeTeX-mode job of 1.3 sends the 1.3 FONT tail with
/// dictionary 0, PAGE with resources 0, contents 0 and no node.
#[test]
#[ignore = "needs TeX Live"]
fn last_zero_numbers_nothing() {
    let r10 = tfm("cmr10", None);
    for minor in [1u16, 3] {
        let mut job = Job::new(minor);
        job.blob(1, &need("cmr10.pfb"));
        job.settings(Settings { numbering: Some((0, None)), ..Settings::default() });
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = 1; // XeTeX mode
        job.font(1, &r10, if minor >= 3 { &[0, 1] } else { &[0] });
        job.type1(1, 1, None, None, false, if minor >= 3 { b"\0\x01\x09\0\0\0cmr10.pfb" } else { b"\0" });
        let mut marks = Marks::default();
        marks.text(0, 10 * PT, 1, &r10, b"Ab");
        job.page(0, &marks, Some((0, 0, None)));
        job.render(0, 0, 1);
        if let Err(e) = &job.run()[0] { panic!("minor {minor}: {e:?}"); }
        assert!(String::from_utf8_lossy(&job.pdf()).contains("CMR10"), "minor {minor}");
    }
}


/// `\pdfglyphtounicode{name}{value}`'s pairs of TeX Live's glyphtounicode.tex.
fn glyphtounicode() -> Vec<(Vec<u8>, Vec<u8>)> {
    let text = String::from_utf8(need("glyphtounicode.tex")).unwrap();
    text.lines()
        .filter_map(|line| {
            let rest = line.trim_start().strip_prefix("\\pdfglyphtounicode{")?;
            let (name, rest) = rest.split_once("}{")?;
            let (value, _) = rest.split_once('}')?;
            Some((name.as_bytes().to_vec(), value.as_bytes().to_vec()))
        })
        .collect()
}

/// One Type 1 font (TFM `tfm`, program `pfb`, encoding file `enc`) in a
/// pdfTeX-mode document job of `minor` with \pdfgentounicode; its
/// /ToUnicode's text.
fn tounicode_of(minor: u16, xetex: bool, tfm_name: &str, pfb: &[u8], enc: Option<&[u8]>, pairs: &[(Vec<u8>, Vec<u8>)]) -> Option<String> {
    let metrics = tfm(tfm_name, None);
    let mut job = Job::new(minor);
    job.blob(1, pfb);
    if let Some(enc) = enc {
        job.blob(2, enc);
    }
    job.settings(Settings { gen_to_unicode: true, glyph_unicode: pairs, ..Settings::default() });
    if xetex {
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = 1;
    }
    job.font(1, &metrics, if minor >= 3 { &[0, 1] } else { &[] });
    job.type1(1, 1, enc.map(|_| 2), Some(tfm_name), false, if minor >= 3 { b"\0\0" } else { b"" });
    let mut marks = Marks::default();
    marks.text(0, 10 * PT, 1, &metrics, b"A");
    job.page(0, &marks, None);
    job.render(0, 0, 1);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    let number: usize = pdf.split("/ToUnicode ").nth(1)?.split(' ').next()?.parse().ok()?;
    let object = object_text(&pdf, number);
    let start = object.find("stream\n")? + "stream\n".len();
    Some(object[start..object.rfind("endstream")?].trim_end_matches('\n').to_owned() + "\n")
}

/// From `1 begincodespacerange` on: what the CMap maps, without its name.
fn cmap_body(text: &str) -> &str {
    let start = text.find("1 begincodespacerange").unwrap();
    &text[start..text.find("endcmap").unwrap()]
}

/// NTPF 1.4.1 (held): in a pdfTeX-mode document job of 1.4 a Type 1
/// font's /ToUnicode covers its whole encoding and is laid out as pdfTeX
/// writes it, named as pdfTeX names it for a builtin encoding. CMaps
/// measured with TeX Live 2026 (tests/fixtures/ntpf141).
#[test]
#[ignore = "needs TeX Live"]
fn tounicode_as_pdftex() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ntpf141/");
    // The files keep pdfTeX's newline before `endstream`.
    let fixture = |name: &str| std::fs::read_to_string(format!("{dir}{name}")).unwrap().trim_end_matches('\n').to_owned() + "\n";
    let pairs = glyphtounicode();
    // Builtin encodings: byte for byte.
    for tfm_name in ["cmr10", "cmmi10", "cmsy10", "cmex10"] {
        let pfb = need(&format!("{tfm_name}.pfb"));
        let got = tounicode_of(4, false, tfm_name, &pfb, None, &pairs).unwrap();
        assert_eq!(got, fixture(&format!("TeX-{tfm_name}-builtin-0.cmap")), "{tfm_name}");
    }
    // Encoding files: everything but the name, which needs the file's.
    let cmr10 = need("cmr10.pfb");
    let cases: Vec<(&str, Vec<u8>, Vec<u8>, String)> = vec![
        ("ptmr8r", need("utmr8a.pfb"), need("8r.enc"), fixture("TeX-ptmr8r-8r-0.cmap")),
        ("ecrm1000", need("sfrm1000.pfb"), need("cm-super-t1.enc"), fixture("TeX-ecrm1000-cm-super-t1-0.cmap")),
    ]
    .into_iter()
    .chain(["e1", "e2", "e3", "e4", "e5"].into_iter().map(|e| {
        ("cmr10", cmr10.clone(), fixture(&format!("{e}.enc")).into_bytes(), fixture(&format!("TeX-cmr10-{e}-0.cmap")))
    }))
    .collect();
    for (tfm_name, pfb, enc, want) in &cases {
        let got = tounicode_of(4, false, tfm_name, pfb, Some(enc), &pairs).unwrap();
        assert_eq!(cmap_body(&got), cmap_body(want), "{tfm_name} {}", &want[want.find("CMap (").unwrap()..][..30]);
        assert!(got.contains("/CMapName /NovaTeX-Unicode def"), "{tfm_name}");
    }
    // Below 1.4: the used codes only, as before.
    let got = tounicode_of(3, false, "cmr10", &cmr10, None, &pairs).unwrap();
    assert_eq!(cmap_body(&got), "1 begincodespacerange\n<00> <FF>\nendcodespacerange\n1 beginbfchar\n<41> <0041>\nendbfchar\n");
    // XeTeX mode keeps its own ToUnicode (from the glyph lists).
    assert!(!tounicode_of(4, true, "cmr10", &cmr10, None, &pairs).is_some_and(|got| got.contains("Registry (TeX)")));
}

/// A dictionary's keys in order (`text` from just after `<<`), and
/// whether reading it stopped at an error (an unterminated string, a key
/// that is not a name), as the expected .keys files mark with `!`.
fn dict_keys(text: &str) -> (Vec<String>, bool) {
    const DELIMITERS: &[u8] = b" \t\r\n/[]()<>";
    fn space(bytes: &[u8], at: &mut usize) {
        while *at < bytes.len() && bytes[*at].is_ascii_whitespace() {
            *at += 1;
        }
    }
    fn regular(bytes: &[u8], at: &mut usize) -> usize {
        let start = *at;
        while *at < bytes.len() && !DELIMITERS.contains(&bytes[*at]) {
            *at += 1;
        }
        *at - start
    }
    /// One object; false when it cannot be read.
    fn value(bytes: &[u8], at: &mut usize) -> bool {
        space(bytes, at);
        let Some(&first) = bytes.get(*at) else { return false };
        match first {
            b'(' => {
                let mut depth = 0;
                while *at < bytes.len() {
                    match bytes[*at] {
                        b'\\' => *at += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                *at += 1;
                                return true;
                            }
                        }
                        _ => {}
                    }
                    *at += 1;
                }
                false
            }
            b'[' => {
                *at += 1;
                loop {
                    space(bytes, at);
                    match bytes.get(*at) {
                        None => return false,
                        Some(b']') => {
                            *at += 1;
                            return true;
                        }
                        _ if !value(bytes, at) => return false,
                        _ => {}
                    }
                }
            }
            b'<' if bytes.get(*at + 1) == Some(&b'<') => {
                *at += 2;
                loop {
                    space(bytes, at);
                    if bytes[*at..].starts_with(b">>") {
                        *at += 2;
                        return true;
                    }
                    if bytes.get(*at) != Some(&b'/') {
                        return false;
                    }
                    *at += 1;
                    regular(bytes, at);
                    if !value(bytes, at) {
                        return false;
                    }
                }
            }
            b'<' => match bytes[*at..].iter().position(|&b| b == b'>') {
                Some(end) => {
                    *at += end + 1;
                    true
                }
                None => false,
            },
            b'/' => {
                *at += 1;
                regular(bytes, at);
                true
            }
            b')' | b']' | b'>' => false,
            _ => {
                let number = &bytes[*at..*at + regular(bytes, at)];
                // `n g R`
                let save = *at;
                space(bytes, at);
                let generation = regular(bytes, at);
                space(bytes, at);
                let reference = generation > 0
                    && number.iter().all(u8::is_ascii_digit)
                    && bytes.get(*at) == Some(&b'R')
                    && bytes.get(*at + 1).is_none_or(|b| DELIMITERS.contains(b));
                if reference {
                    *at += 1;
                } else {
                    *at = save;
                }
                true
            }
        }
    }
    let bytes = text.as_bytes();
    let mut at = 0;
    let mut keys = Vec::new();
    loop {
        space(bytes, &mut at);
        if at >= bytes.len() || bytes[at..].starts_with(b">>") {
            return (keys, false);
        }
        if bytes[at] != b'/' {
            return (keys, true);
        }
        at += 1;
        let start = at;
        regular(bytes, &mut at);
        keys.push(format!("/{}", &text[start..at]));
        if !value(bytes, &mut at) {
            return (keys, true);
        }
    }
}

/// The font dictionary's keys in pdfTeX's order, \pdffontattr's text after
/// the backend's own keys on a line of its own (NTPF 1.4.1 item 3). The
/// expected files (key lists measured from pdfTeX) are read from the
/// directory NOVATEX_FONT_ATTR_EXPECTED names; without it the test says so
/// and passes.
#[test]
fn font_attr_keys_as_pdftex() {
    let Ok(dir) = std::env::var("NOVATEX_FONT_ATTR_EXPECTED") else {
        return skipped("font_attr_keys_as_pdftex", "NOVATEX_FONT_ATTR_EXPECTED is not set");
    };
    if !std::path::Path::new(&dir).is_dir() {
        return skipped("font_attr_keys_as_pdftex", &format!("{dir} was not found"));
    }
    for case in ["basic", "empty", "fallback", "first-font", "last-wins", "syntax", "tounicode"] {
        let attrs = std::fs::read_to_string(format!("{dir}/{case}.attrs")).unwrap();
        let keys = std::fs::read_to_string(format!("{dir}/{case}.keys")).unwrap();
        // A line without a third field: no \pdffontattr; with one, even
        // empty, the text.
        let fonts: Vec<(String, Option<String>)> = attrs
            .lines()
            .map(|line| {
                let mut fields = line.splitn(3, '\t');
                fields.next();
                (fields.next().unwrap().to_owned(), fields.next().map(str::to_owned))
            })
            .collect();
        let metrics: Vec<Font> = fonts.iter().map(|(name, _)| tfm(&name.to_lowercase(), None)).collect();
        let mut job = Job::new(4);
        for (index, (name, _)) in fonts.iter().enumerate() {
            job.blob(index as u32 + 1, &need(&format!("{}.pfb", name.to_lowercase())));
        }
        let pairs = vec![(b"A".to_vec(), b"0041".to_vec())];
        job.settings(Settings { gen_to_unicode: case == "tounicode", glyph_unicode: &pairs, ..Settings::default() });
        let mut marks = Marks::default();
        for (index, (name, attr)) in fonts.iter().enumerate() {
            let id = index as u32 + 1;
            job.font(id, &metrics[index], &[0, id]);
            job.type1(id, id, None, Some(&name.to_lowercase()), false, b"\0\0");
            if let Some(attr) = attr {
                let mut w = Writer::default();
                w.u32(id).bytes(attr.as_bytes());
                job.send(wire::FONT_ATTR, w);
            }
            marks.text(0, (10 + 12 * index as i32) * PT, id, &metrics[index], b"A");
        }
        job.page(0, &marks, None);
        job.render(0, 0, 1);
        let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
        for line in keys.lines() {
            let (name, want) = line.split_once('\t').unwrap();
            let at = pdf.find(&format!("+{name} /FontDescriptor")).unwrap_or_else(|| panic!("{case}: {name}"));
            let start = pdf[..at].rfind("<<").unwrap() + 2;
            let end = start + pdf[start..].find("endobj").unwrap();
            let dict = &pdf[start..end];
            let (want, error) = want.split_once('\t').map_or((want, false), |(keys, _)| (keys, true));
            let (keys, stopped) = dict_keys(dict);
            assert_eq!((keys.join(" ").as_str(), stopped), (want, error), "{case}: {name}: {dict:?}");
            if let Some(attr) = &fonts.iter().find(|(font, _)| font == name).unwrap().1 {
                assert!(dict.contains(&format!("\n{attr} >>")), "{case}: {name}: {dict:?}");
            }
        }
    }
}

/// Timing (not a check): RENDER of pages 4..8 in jobs of 13 and 239
/// pages of cmr10 text. `cargo test --release -- --ignored range_cost --nocapture`
#[test]
#[ignore = "needs TeX Live; a timing"]
fn range_cost() {
    let r10 = tfm("cmr10", None);
    for count in [13u32, 239] {
        let mut job = Job::new(4);
        job.blob(1, &need("cmr10.pfb"));
        job.settings(Settings::default());
        job.font(1, &r10, &[0, 1]);
        job.type1(1, 1, None, Some("cmr10"), false, b"\0\0");
        for index in 0..count {
            let mut marks = Marks::default();
            for line in 0..45 {
                marks.text(0, (10 + 12 * line) * PT, 1, &r10, b"The quick brown fox jumps over the lazy dog again.");
            }
            job.page(index, &marks, None);
        }
        let mut server = Server::new();
        for (kind, payload) in &job.messages {
            server.handle(*kind, payload.clone());
        }
        let mut render = Writer::default();
        render.u8(0).u32(4).u32(8).u8(0);
        let mut times = Vec::new();
        for _ in 0..5 {
            let start = std::time::Instant::now();
            match server.handle(wire::RENDER, render.out.clone()) {
                Step::Reply(wire::DONE, _) => {}
                _ => panic!("no PDF"),
            }
            times.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        eprintln!("{count} pages: {:?} ms", times.iter().map(|t| format!("{t:.2}")).collect::<Vec<_>>());
    }
}

/// NATIVE's file name, an absolute path that may hold
/// the user's home, never reaches the PDF: not in /FontName, /BaseFont,
/// the font file, a comment or metadata, compressed or not.
#[test]
#[ignore = "needs TeX Live"]
fn native_file_name_stays_out_of_the_pdf() {
    let path = b"/Users/secret-home-x/Library/Fonts/lmroman10-regular.otf";
    let mut job = Job::new(4);
    job.blob(1, &need("lmroman10-regular.otf"));
    job.settings(Settings::default());
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
    job.messages[at].1[0] = 1; // XeTeX mode
    let mut w = Writer::default();
    w.u64(7).bytes(path).u32(0);
    for value in [10.0f32, 1.0, 0.0, 0.0] {
        w.u32(value.to_bits());
    }
    w.u32(0x0000_00FF).u8(0).u8(0).u32(1);
    job.send(wire::NATIVE, w);
    let mut marks = Marks::default();
    marks.count += 1;
    marks.out.u8(10).u32((10 * PT) as u32).u32((20 * PT) as u32).u64(7).u32(3);
    for (glyph, x) in [(36u16, 0), (37, 5 * PT), (38, 10 * PT)] {
        marks.out.u16(glyph).u16(0).u32(x as u32).u32(0);
    }
    job.page(0, &marks, None);
    job.render(0, 0, 1);
    let pdf = job.pdf();
    let mut texts = vec![pdf.clone()];
    let mut from = 0;
    while let Some(start) = pdf[from..].windows(7).position(|w| w == b"stream\n" || w == b"stream\r").map(|at| from + at + 7) {
        let start = if pdf.get(start) == Some(&b'\n') { start + 1 } else { start };
        let end = start + pdf[start..].windows(9).position(|w| w == b"endstream").unwrap();
        if let Ok(data) = crate::pdf::inflate::inflate_zlib(&pdf[start..end], true, 1 << 30) {
            texts.push(data);
        }
        from = end + 9;
    }
    assert!(texts.len() > 2, "the PDF's streams were found");
    assert!(texts.iter().any(|text| String::from_utf8_lossy(text).contains("+LMRoman10-Regular")), "the PostScript name is the font's name");
    for text in &texts {
        for needle in [b"secret-home".as_slice(), b"/Users/", b"lmroman10-regular.otf"] {
            assert!(!text.windows(needle.len()).any(|w| w == needle), "{:?} in the PDF", String::from_utf8_lossy(needle));
        }
    }
}

// Engine 1 (XeTeX mode) honours the records engine 0 does: the job's
// objects, links, destinations, outlines, the information dictionary,
// the catalog's entries and images.

/// A XeTeX-mode job: Latin Modern through NATIVE, "ABC" at (10pt, 20pt),
/// then `objects` and the marks `extra` adds, rendered as one page.
fn xetex_job(settings: Settings<'_>, objects: impl FnOnce(&mut Job), extra: impl FnOnce(&mut Marks)) -> Job {
    let mut job = Job::new(4);
    job.blob(1, &need("lmroman10-regular.otf"));
    job.settings(settings);
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
    job.messages[at].1[0] = 1; // XeTeX mode
    let mut w = Writer::default();
    w.u64(7).bytes(b"lmroman10-regular.otf").u32(0);
    for value in [10.0f32, 1.0, 0.0, 0.0] {
        w.u32(value.to_bits());
    }
    w.u32(0x0000_00FF).u8(0).u8(0).u32(1);
    job.send(wire::NATIVE, w);
    objects(&mut job);
    let mut marks = Marks::default();
    marks.count += 1;
    marks.out.u8(10).u32((10 * PT) as u32).u32((20 * PT) as u32).u64(7).u32(3);
    for (glyph, x) in [(36u16, 0), (37, 5 * PT), (38, 10 * PT)] {
        marks.out.u16(glyph).u16(0).u32(x as u32).u32(0);
    }
    extra(&mut marks);
    job.page(0, &marks, None);
    job.render(0, 0, 1);
    job
}

/// The PDF's text with each Flate stream's data inflated after it, so
/// the objects of object streams can be searched.
fn readable(pdf: &[u8]) -> String {
    let find = |from: usize, needle: &[u8]| pdf[from..].windows(needle.len()).position(|w| w == needle).map(|at| from + at);
    let mut text = String::from_utf8_lossy(pdf).into_owned();
    let mut from = 0;
    while let Some(start) = find(from, b">>\nstream\n").map(|at| at + 10) {
        let end = find(start, b"endstream").unwrap();
        if let Ok(data) = crate::pdf::inflate::inflate_zlib(&pdf[start..end], true, 1 << 30) {
            text.push_str("\n%inflated\n");
            text.push_str(&String::from_utf8_lossy(&data));
        }
        from = end;
    }
    text
}

/// With NTPF_PDF_DIR set, `pdf` is also written there as `<name>.pdf`.
fn dump(name: &str, pdf: &[u8]) {
    if let Some(dir) = std::env::var_os("NTPF_PDF_DIR") {
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.pdf")), pdf).unwrap();
    }
}

/// A XeTeX job without any of the records is written as before.
#[test]
#[ignore = "needs TeX Live"]
fn an_engine_1_job_without_records_keeps_its_bytes() {
    let pdf = xetex_job(Settings::default(), |_| {}, |marks| {
        marks.rule(0, 30 * PT, 50 * PT, PT / 2);
    })
    .pdf();
    assert_eq!(md5_hex(&pdf), "ede75ef8811e28db8cb8b330d273281a");
}

/// Each object of the PDF's object streams, by number.
fn compressed_objects(pdf: &[u8]) -> std::collections::HashMap<usize, String> {
    let find = |from: usize, needle: &[u8]| pdf[from..].windows(needle.len()).position(|w| w == needle).map(|at| from + at);
    let mut objects = std::collections::HashMap::new();
    let mut from = 0;
    while let Some(at) = find(from, b"/Type/ObjStm") {
        let dict_start = pdf[..at].windows(2).rposition(|w| w == b"<<").unwrap();
        let body = find(at, b">>\nstream\n").unwrap();
        let dict = String::from_utf8_lossy(&pdf[dict_start..body]).into_owned();
        let number = |key: &str| -> usize {
            let rest = &dict[dict.find(key).unwrap() + key.len()..];
            rest.trim_start().split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
        };
        let (count, first) = (number("/N"), number("/First"));
        let start = body + 10;
        let end = find(start, b"endstream").unwrap();
        let data = crate::pdf::inflate::inflate_zlib(&pdf[start..end], true, 1 << 30).unwrap();
        let head: Vec<usize> = String::from_utf8_lossy(&data[..first]).split_whitespace().map(|field| field.parse().unwrap()).collect();
        for index in 0..count {
            let offset = first + head[2 * index + 1];
            let next = if index + 1 < count { first + head[2 * index + 3] } else { data.len() };
            objects.insert(head[2 * index], String::from_utf8_lossy(&data[offset..next]).trim().to_owned());
        }
        from = end;
    }
    objects
}

/// The numbers of a `/Rect [..]` or a destination's `/XYZ x y`.
fn numbers_after(text: &str, key: &str, count: usize) -> Vec<f64> {
    let rest = &text[text.find(key).unwrap_or_else(|| panic!("{key} missing in {text}")) + key.len()..];
    rest.split(|c: char| c.is_whitespace() || c == '[' || c == ']').filter(|field| !field.is_empty()).take(count).map(|field| field.parse().unwrap()).collect()
}

/// Links (tag 7), a named destination (tag 8), OBJECT 7 page references,
/// outlines, \pdfinfo's /Title and the catalog's entries, in XeTeX mode:
/// as the pdfTeX-mode writer writes them, at the page's xdvipdfmx geometry.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_writes_links_destinations_outlines_and_info() {
    let settings = Settings {
        // XeTeX mode takes /OpenAction from the catalog's text only.
        outlines: (Some(2), 13),
        info: (b"/Title (XeTeX records)", false),
        catalog: b"/PageMode /UseOutlines /OpenAction 3 0 R",
        ..Settings::default()
    };
    let job = xetex_job(
        settings,
        |job| {
            // As outlines_use_the_structured_actions_and_titles: 1..=3
            // actions, 4..=6 titles, 7 the destination "sec", 8 page 1,
            // 9..=12 annotations, 13..=15 the outline entries.
            direct(job, 1, |w| {
                w.u8(1).u8(1).u8(0).u8(1).bytes(b"sec").u8(0);
            });
            direct(job, 2, |w| {
                w.u8(1).u8(2).u8(0).u32(1).bytes(b"/Fit").u8(0);
            });
            direct(job, 3, |w| {
                w.u8(1).u8(2).u8(0).u32(1).bytes(b"/Fit").u8(0);
            });
            for (number, title) in [(4, &b"A"[..]), (5, b"C"), (6, b"B")] {
                direct(job, number, |w| {
                    w.u8(0).bytes(title);
                });
            }
            let mut w = Writer::default();
            w.u32(7).u8(8).u8(1).bytes(b"sec");
            job.send(wire::OBJECT, w);
            job.page_object(8, 1);
            for number in 9..=12 {
                let mut w = Writer::default();
                w.u32(number).u8(2);
                job.send(wire::OBJECT, w);
            }
            for (number, fields) in [(13, [1, 4, 1, 0, 15, 14, 14, 0]), (14, [2, 5, 0, 0, 0, 0, 0, 13]), (15, [2, 6, 0, 13, 0, 0, 0, 0])] {
                let mut w = Writer::default();
                w.u32(number).u8(6).u32(fields[0] as u32).u32(fields[1] as u32).u32(fields[2] as u32).bytes(b"");
                for field in &fields[3..] {
                    w.u32(*field as u32);
                }
                job.send(wire::OBJECT, w);
            }
        },
        |marks| {
            // A link to "sec" over (10pt, 40pt)..(50pt, 47pt), a URI link,
            // and the destination "sec" at (10pt, 60pt).
            marks.count += 1;
            marks.out.u8(7).u8(1).u32(9).u32((10 * PT) as u32).u32((40 * PT) as u32).u32((50 * PT) as u32).u32((47 * PT) as u32);
            marks.out.u8(1).bytes(b"/Border [0 0 0]").u8(1).u8(0).u8(1).bytes(b"sec").u8(0);
            marks.count += 1;
            marks.out.u8(7).u8(1).u32(10).u32(0).u32((70 * PT) as u32).u32((40 * PT) as u32).u32((77 * PT) as u32);
            // XeTeX mode: the engine gives a link's /A dictionary as user text.
            marks.out.u8(1).bytes(b"").u8(0).bytes(b"<< /S /URI /URI (https://example.org) >>");
            marks.count += 1;
            marks.out.u8(8).u8(1).bytes(b"sec").u8(0).u8(0).u32((10 * PT) as u32).u32((60 * PT) as u32);
            for _ in 0..4 {
                marks.out.u32(0);
            }
        },
    );
    let pdf = job.pdf();
    dump("engine1-links", &pdf);
    let text = String::from_utf8_lossy(&pdf).into_owned();
    let objects = compressed_objects(&pdf);
    let flat = |number: usize| object_text(&text, number).split_whitespace().collect::<Vec<_>>().join(" ");
    // The page is the job's object 8, with both annotations.
    let page = objects.get(&8).unwrap_or_else(|| panic!("object 8 is not the page: {objects:?}"));
    assert!(page.contains("/Type/Page"), "{page}");
    assert!(page.contains("/Annots[9 0 R 10 0 R]"), "{page}");
    assert_eq!(text.matches("/Type /Annot\n").count(), 2);
    assert!(flat(9).contains("/Subtype /Link /Border [0 0 0]") && flat(9).contains("/A << /S /GoTo /D (sec) >>"), "{}", flat(9));
    assert!(flat(10).contains("/Subtype /Link /Rect") && flat(10).contains("/A << /S /URI /URI (https://example.org) >>"), "{}", flat(10));
    // xdvipdfmx's A4 with TeX's origin 72bp from the top left.
    let x = |h: i32| 72.0 + f64::from(h) / 65781.76;
    let y = |v: i32| 841.89 - 72.0 - f64::from(v) / 65781.76;
    let rect: Vec<f64> = numbers_after(&flat(9), "/Rect", 4);
    for (got, want) in rect.iter().zip([x(10 * PT), y(47 * PT), x(50 * PT), y(40 * PT)]) {
        assert!((got - want).abs() < 0.002, "/Rect {rect:?}");
    }
    // The destination, its name in the name tree.
    assert!(flat(7).starts_with("7 0 obj << /D [8 0 R /XYZ"), "{}", flat(7));
    let xyz = numbers_after(&flat(7), "/XYZ", 2);
    assert!((xyz[0] - x(10 * PT)).abs() < 0.002 && (xyz[1] - y(60 * PT)).abs() < 0.002, "/XYZ {xyz:?}");
    assert!(text.contains("/Names [(sec) 7 0 R]"), "the name tree");
    // The outlines and actions.
    assert!(flat(1).ends_with("<< /S /GoTo /D (sec) >>"), "{}", flat(1));
    assert!(flat(3).ends_with("<< /S /GoTo /D [8 0 R /Fit] >>"), "{}", flat(3));
    assert!(flat(13).contains("/Title 4 0 R /A 1 0 R") && flat(13).contains("/First 14 0 R"), "{}", flat(13));
    // The outlines' root as engine 0 writes it (outlines_use_the_structured_actions_and_titles),
    // without /Type as the XDV driver writes it.
    assert!(text.contains(" obj\n<<\n/First 13 0 R\n/Last 15 0 R\n/Count 3\n"), "the outlines' root");
    assert!(!text.contains("/Type /Outlines"));
    // The catalog and the information dictionary.
    let catalog = objects.values().find(|object| object.contains("/Type/Catalog")).expect("a catalog");
    for entry in ["/Outlines ", "/Names ", "/PageMode /UseOutlines", "/OpenAction 3 0 R"] {
        assert!(catalog.contains(entry), "{entry} in {catalog}");
    }
    assert_eq!(catalog.matches("/OpenAction").count(), 1, "{catalog}");
    let info = objects.values().find(|object| object.contains("/Producer")).expect("an information dictionary");
    assert!(info.contains("/Title (XeTeX records)") && info.contains("/CreationDate"), "{info}");
    // The glyphs are xdvipdfmx's still.
    assert!(readable(&pdf).contains("/Type/Font"), "the native font");
}

/// OBJECT 3 and an image mark (tag 5) in XeTeX mode: the image XObject,
/// in the page's resources, placed by a Do at TeX's position.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_writes_images() {
    let job = xetex_job(
        Settings::default(),
        |job| {
            job.blob(4, &fixture14("a.png"));
            image14(job, 1, 4, "./a.png", &[], 0, 0);
        },
        |marks| {
            marks.image(10 * PT, 50 * PT, 1, 6_578_176, 3_289_088);
        },
    );
    let pdf = job.pdf();
    dump("engine1-image", &pdf);
    let text = String::from_utf8_lossy(&pdf).into_owned();
    assert!(object_text(&text, 1).contains("/Subtype /Image"), "{}", object_text(&text, 1));
    let objects = compressed_objects(&pdf);
    let page = objects.values().find(|object| object.contains("/Type/Page") && !object.contains("/Type/Pages")).expect("a page");
    let resources: usize = page.split("/Resources ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(objects[&resources].contains("/XObject<</Im1 1 0 R>>"), "{}", objects[&resources]);
    let all = readable(&pdf);
    let placed = all.find("/Im1 Do\nQ").expect("a Do of the image");
    let cm = &all[all[..placed].rfind("q\n").unwrap()..placed];
    // 100bp by 50bp, its lower left at (10pt, -50pt) from TeX's origin.
    assert_eq!(cm, "q\n100 0 0 50 9.963 -49.813 cm\n");
    // Text after the image is still shown.
    assert!(all[placed..].contains("BT") || all[..placed].contains("BT"), "the glyphs");
}

/// An included PDF page (OBJECT 3 of g.pdf) in XeTeX mode: its form
/// XObject with what it uses copied, placed as out_image places a PDF.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_writes_pdf_images() {
    let job = xetex_job(
        Settings::default(),
        |job| {
            job.blob(3, &fixture14("g.pdf"));
            image14(job, 1, 3, "./g.pdf", &[], 0, 0);
        },
        |marks| {
            marks.image(10 * PT, 150 * PT, 1, 6_578_176, 6_578_176);
        },
    );
    let pdf = job.pdf();
    dump("engine1-pdf-image", &pdf);
    let text = String::from_utf8_lossy(&pdf).into_owned();
    let image = object_text(&text, 1);
    assert!(image.contains("/Subtype /Form") && image.contains("/BBox"), "{image}");
    let objects = compressed_objects(&pdf);
    let page = objects.values().find(|object| object.contains("/Type/Page") && !object.contains("/Type/Pages")).expect("a page");
    let resources: usize = page.split("/Resources ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(objects[&resources].contains("/XObject<</Im1 1 0 R>>"), "{}", objects[&resources]);
    let all = readable(&pdf);
    let placed = all.find("/Im1 Do\nQ").expect("a Do of the image");
    let cm = &all[all[..placed].rfind("q\n").unwrap()..placed];
    assert!(cm.ends_with(" cm\n") && cm.split_whitespace().count() == 8, "{cm}");
    // Every reference resolves to an object the PDF holds.
    let held = |number: usize| text.contains(&format!("\n{number} 0 obj\n")) || objects.contains_key(&number);
    for part in text.split(" 0 R") {
        if let Some(number) = part.rsplit(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<usize>().ok()) {
            assert!(held(number), "{number} 0 R is not in the PDF");
        }
    }
}

/// A link on page 2 to a destination on page 1, rendered whole and as
/// the range of page 2 alone: each page keeps its annotations and the
/// job's page number (OBJECT 7), an unshipped destination points at the
/// first written page.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_writes_records_of_a_range() {
    let job = |first: u32| {
        let mut job = xetex_job(
            Settings::default(),
            |job| {
                let mut w = Writer::default();
                w.u32(1).u8(8).u8(1).bytes(b"sec");
                job.send(wire::OBJECT, w);
                job.page_object(2, 2);
                let mut marks = Marks::default();
                marks.count += 1;
                marks.out.u8(7).u8(0).u32(0).u32((40 * PT) as u32).u32((50 * PT) as u32).u32((47 * PT) as u32);
                marks.out.u8(1).bytes(b"").u8(1).u8(0).u8(1).bytes(b"sec").u8(0);
                job.page(1, &marks, None);
            },
            |marks| {
                marks.count += 1;
                marks.out.u8(8).u8(1).bytes(b"sec").u8(1).u32((10 * PT) as u32).u32((60 * PT) as u32);
                for _ in 0..4 {
                    marks.out.u32(0);
                }
            },
        );
        job.messages.pop();
        job.render(0, first, 2);
        job
    };
    for first in [0, 1] {
        let pdf = job(first).pdf();
        dump(&format!("engine1-range-{first}"), &pdf);
        let text = String::from_utf8_lossy(&pdf).into_owned();
        let objects = compressed_objects(&pdf);
        let page = objects.get(&2).unwrap_or_else(|| panic!("object 2 is not page 2: {objects:?}"));
        assert!(page.contains("/Type/Page") && page.contains("/Annots["), "{page}");
        let flat = object_text(&text, 1).split_whitespace().collect::<Vec<_>>().join(" ");
        if first == 0 {
            assert!(flat.starts_with("1 0 obj << /D [") && flat.contains("/Fit]"), "{flat}");
            assert!(text.contains("/Names [(sec) 1 0 R]"), "the name tree");
        } else {
            assert_eq!(flat, "1 0 obj [2 0 R /Fit]");
        }
    }
}

// NTPF 1.5 and XeTeX mode as the XDV driver writes it: recorded streams
// (tests/fixtures/ntpf15), each as 1.4 and 1.5 jobs.

pub(crate) fn fixture15(name: &str) -> Job {
    let data = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ntpf15").join(name)).unwrap();
    let mut input = &data[..];
    let mut messages = Vec::new();
    while let Some(message) = wire::read_message(&mut input).unwrap() {
        messages.push(message);
    }
    Job { messages }
}

/// The keys of a dictionary's text, in order, at its top level.
fn top_keys(dict: &str) -> Vec<String> {
    let dict = dict.trim_start();
    dict_keys(dict.strip_prefix("<<").unwrap_or(dict)).0
}

/// Images: one shared PNG and three PDF pages (rotated 90, cropped, with a
/// /Group), shown five times. 1.5 names PDF pages /Fm⟨index⟩ and gives
/// each a /Matrix; 1.4 names them /Im⟨index⟩ with a /Matrix only where
/// the page is rotated. No /PTEX keys, no page /Group.
#[test]
fn xetex_images_as_the_xdv_driver_writes_them() {
    for (name, prefixes, matrices) in [
        ("e1-images-15.ntpf", ["Im", "Fm", "Fm", "Fm"], [None, Some("[0 -1 1 0 0 200]"), Some("[1 0 0 1 0 0]"), Some("[1 0 0 1 0 0]")]),
        ("e1-images-14.ntpf", ["Im", "Im", "Im", "Im"], [None, Some("[0 -1 1 0 0 200]"), None, None]),
    ] {
        let pdf = fixture15(name).pdf();
        let text = String::from_utf8_lossy(&pdf).into_owned();
        let objects = compressed_objects(&pdf);
        let page = objects.values().find(|object| object.contains("/Type/Page") && !object.contains("/Type/Pages")).expect("a page");
        assert!(!page.contains("/Group"), "{name}: {page}");
        let resources: usize = page.split("/Resources ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        let entries: String = (0..4).map(|index| format!("/{}{index} {} 0 R", prefixes[index], index + 1)).collect();
        assert!(objects[&resources].contains(&format!("/XObject<<{entries}>>")), "{name}: {}", objects[&resources]);
        for (index, matrix) in matrices.iter().enumerate() {
            let object = object_text(&text, index + 1);
            match matrix {
                Some(matrix) => assert!(object.contains(&format!("/Matrix {matrix}\n")), "{name} {index}: {object}"),
                None => assert!(!object.contains("/Matrix"), "{name} {index}: {object}"),
            }
            assert!(!object.contains("/PTEX"), "{name} {index}: {object}");
        }
        assert!(object_text(&text, 3).contains("/BBox [10 20 210 320]"));
        assert!(object_text(&text, 4).contains("/Group "));
        let all = readable(&pdf);
        let shown: Vec<&str> = all.lines().filter(|line| line.ends_with(" Do")).collect();
        let expected: Vec<String> = [0, 1, 2, 0, 3].iter().map(|&index| format!("/{}{index} Do", prefixes[index])).collect();
        assert_eq!(shown, expected, "{name}");
        // Each placed box's lower left is its tag 5 position, from TeX's
        // origin (the page's cm), y upwards.
        let job = fixture15(name);
        let page = &job.messages.iter().find(|(kind, _)| *kind == wire::PAGE).unwrap().1;
        let mut r = Reader::new(page);
        r.u32().unwrap();
        r.u32().unwrap();
        r.u32().unwrap();
        if r.u8().unwrap() == 1 {
            for _ in 0..4 {
                r.u32().unwrap();
            }
            r.bytes().unwrap();
            r.bytes().unwrap();
        }
        let marks: Vec<[i32; 5]> = (0..r.count().unwrap())
            .map(|_| {
                assert_eq!(r.u8().unwrap(), 5, "{name}: only image marks");
                [r.i32().unwrap(), r.i32().unwrap(), r.i32().unwrap(), r.i32().unwrap(), r.i32().unwrap()]
            })
            .collect();
        assert_eq!(marks.len(), 5);
        let lines: Vec<&str> = all.lines().collect();
        let placed: Vec<(Vec<f64>, &str)> = lines
            .windows(2)
            .filter(|pair| pair[1].ends_with(" Do") && pair[0].ends_with(" cm"))
            .map(|pair| (pair[0].split_whitespace().take(6).map(|n| n.parse().unwrap()).collect(), pair[1]))
            .collect();
        for (mark, (cm, shown)) in marks.iter().zip(&placed) {
            let index = mark[2] as usize;
            let object = object_text(&text, index);
            let (mut x, mut y) = (cm[4], cm[5]);
            if object.contains("/Subtype /Form") {
                let bbox = numbers_after(object, "/BBox", 4);
                let m = if object.contains("/Matrix") { numbers_after(object, "/Matrix", 6) } else { vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
                let corners = [(bbox[0], bbox[1]), (bbox[2], bbox[1]), (bbox[0], bbox[3]), (bbox[2], bbox[3])];
                let px = corners.iter().map(|&(a, b)| m[0] * a + m[2] * b + m[4]).fold(f64::MAX, f64::min);
                let py = corners.iter().map(|&(a, b)| m[1] * a + m[3] * b + m[5]).fold(f64::MAX, f64::min);
                // The box's own lower left (x0, y0), taken as points:
                // the origin is the reference point less (x0, y0)·72/72.27,
                // each axis by its own scale.
                x += cm[0] * px * 72.0 / 72.27;
                y += cm[3] * py * 72.0 / 72.27;
            }
            let (want_x, want_y) = (f64::from(mark[0]) / 65781.76, -f64::from(mark[1]) / 65781.76);
            assert!((x - want_x).abs() < 0.002 && (y - want_y).abs() < 0.002, "{name} {shown}: ({x}, {y}) for ({want_x}, {want_y})");
        }
    }
}

/// hyperref's records: a GoTo link (kind 1, its action given as user
/// text), a URI annotation without /Type (kind 0), three destinations,
/// One (closed) > Two, then Three without /A; /Info and the catalog.
/// The 1.4 and 1.5 jobs give the same PDF.
#[test]
fn xetex_links_outlines_info_and_catalog_as_the_xdv_driver_writes_them() {
    let pdf = fixture15("e1-links-15.ntpf").pdf();
    assert_eq!(fixture15("e1-links-14.ntpf").pdf(), pdf);
    let text = String::from_utf8_lossy(&pdf).into_owned();
    let objects = compressed_objects(&pdf);
    let page_number = objects.iter().find(|(_, object)| object.contains("/Type/Page") && !object.contains("/Type/Pages")).map(|(n, _)| *n).unwrap();
    let page = &objects[&page_number];
    let annots: Vec<usize> = page.split("/Annots[").nth(1).unwrap().split(']').next().unwrap().split(" 0 R").filter_map(|n| n.trim().parse().ok()).collect();
    assert_eq!(annots.len(), 2, "{page}");
    let dict = |number: usize| {
        let object = object_text(&text, number);
        object[object.find("<<").unwrap()..object.rfind(">>").unwrap() + 2].to_owned()
    };
    let mut goto = None;
    let mut uri = None;
    for &number in &annots {
        let mut keys = top_keys(&dict(number));
        keys.sort();
        if dict(number).contains("/URI") { uri = Some(keys) } else { goto = Some(keys) }
    }
    let sorted = |keys: &[&str]| {
        let mut keys: Vec<String> = keys.iter().map(|key| key.to_string()).collect();
        keys.sort();
        keys
    };
    assert_eq!(goto.unwrap(), sorted(&["/Type", "/Subtype", "/Border", "/H", "/C", "/Rect", "/A"]));
    assert_eq!(uri.unwrap(), sorted(&["/Subtype", "/Border", "/A", "/Rect"]));
    // The destinations.
    let names = text.split("/Names [").nth(1).unwrap().split(']').next().unwrap();
    assert_eq!(names.matches(" 0 R").count(), 3, "{names}");
    // The outlines: a root without /Type, One closed over Two, Three
    // without /A.
    let catalog = objects.values().find(|object| object.contains("/Type/Catalog")).unwrap();
    let root: usize = catalog.split("/Outlines ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    let root_text = dict(root);
    assert_eq!(top_keys(&root_text), ["/First", "/Last", "/Count"]);
    assert!(root_text.contains("/Count 2"), "{root_text}");
    let first: usize = root_text.split("/First ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    let last: usize = root_text.split("/Last ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(dict(first).contains("/Count -1") && dict(first).contains("/A "), "{}", dict(first));
    assert!(!top_keys(&dict(last)).contains(&"/A".to_owned()), "{}", dict(last));
    assert!(dict(last).contains(&format!("/Dest [{page_number} 0 R /XYZ 0 100 null]")), "{}", dict(last));
    // /Info and the catalog.
    let info = objects.values().find(|object| object.contains("/Producer")).unwrap();
    let mut info_keys = top_keys(info);
    info_keys.sort();
    assert_eq!(info_keys, sorted(&["/Title", "/Creator", "/CreationDate", "/Producer"]), "{info}");
    assert!(info.contains("/Title(My Title)") && info.contains("/Creator(LaTeX with hyperref)"), "{info}");
    assert!(catalog.contains("/PageMode/UseOutlines"), "{catalog}");
    assert_eq!(catalog.matches("/OpenAction").count(), 1, "{catalog}");
    assert!(catalog.contains(&format!("/OpenAction[{page_number} 0 R/Fit]")), "{catalog}");
}

/// OBJECT 6's action 0 is no action in any minor version.
#[test]
fn an_outline_with_action_0_is_refused() {
    match fixture15("e1-action0-15.ntpf").run().pop().expect("a reply") {
        Err((code, fields)) => assert_eq!((code, fields[0].as_str()), (14, "OBJECT 6 with action 0")),
        Ok(_) => panic!("a PDF"),
    }
}

/// pdfTeX mode: a 1.5 OBJECT 3 with prefix 0 and matrix 0 gives the 1.4
/// bytes; other values are ERROR 14.
#[test]
#[ignore = "needs TeX Live"]
fn a_1_5_pdftex_image_gives_the_1_4_bytes() {
    let job = |minor: u16, trailing: &[u8]| {
        let mut job = Job::new(minor);
        job.blob(3, &fixture14("g.pdf")).blob(4, &fixture14("a.png"));
        job.settings(Settings::default());
        image14(&mut job, 1, 3, "./g.pdf", &[], 0, 0);
        job.messages.last_mut().unwrap().1.extend_from_slice(trailing);
        image14(&mut job, 2, 4, "./a.png", &[], 0, 0);
        job.messages.last_mut().unwrap().1.extend_from_slice(trailing);
        let mut marks = Marks::default();
        marks.image(0, 100 * PT, 1, 6_578_176, 6_578_176);
        marks.image(0, 200 * PT, 2, 6_578_176, 6_578_176);
        job.page(0, &marks, None);
        job.render(0, 0, 1);
        job
    };
    assert_eq!(job(5, &[0, 0]).pdf(), job(4, &[]).pdf());
    for trailing in [[2u8, 0], [0, 2]] {
        assert!(matches!(job(5, &trailing).run().pop(), Some(Err((14, _)))), "{trailing:?}");
    }
}

/// pdfTeX mode keeps /A for an outline entry whose action is an empty user
/// action (`\pdfoutline user{}`), pointing at the empty object.
#[test]
fn pdftex_outlines_keep_an_empty_user_action() {
    let mut job = Job::new(5);
    job.settings(Settings { outlines: (None, 3), ..Settings::default() });
    direct(&mut job, 1, |w| {
        w.u8(1).u8(0).bytes(b"");
    });
    direct(&mut job, 2, |w| {
        w.u8(0).bytes(b"A");
    });
    let mut w = Writer::default();
    w.u32(3).u8(6).u32(1).u32(2).u32(0).bytes(b"");
    for field in [0u32, 0, 0, 0, 0] {
        w.u32(field);
    }
    job.send(wire::OBJECT, w);
    job.page(0, &Marks::default(), None);
    job.render(0, 0, 1);
    let pdf = String::from_utf8_lossy(&job.pdf()).into_owned();
    assert!(object_text(&pdf, 3).contains("/A 1 0 R"), "{}", object_text(&pdf, 3));
    assert!(pdf.contains("/Type /Outlines"));
}

/// XeTeX mode's /Producer: SETTINGS' producer when the job gives one
/// (with the 1.4 tail, numbering nothing), unless \pdfinfo names /Producer.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_producer_from_settings_unless_the_info_gives_one() {
    for (info, expected) in [(&b""[..], "/Producer(TestProducer)"), (b"/Producer(X)", "/Producer(X)")] {
        let mut job = xetex_job(Settings { numbering: Some((0, None)), info: (info, false), ..Settings::default() }, |_| {}, |_| {});
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1.extend(settings14(None, b"TestProducer"));
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::PAGE).unwrap();
        job.messages[at].1.extend([0u8; 9].into_iter().chain([0u8; 8]));
        let pdf = job.pdf();
        let objects = compressed_objects(&pdf);
        let info = objects.values().find(|object| object.contains("/Producer")).expect("an information dictionary");
        assert!(info.contains(expected) && info.matches("/Producer").count() == 1, "{info}");
    }
}

/// XeTeX mode: a link whose action is an empty user action is written as
/// pdfTeX mode writes it, without /Subtype and /A.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_link_with_an_empty_user_action() {
    let pdf = xetex_job(Settings::default(), |_| {}, |marks| {
        marks.count += 1;
        marks.out.u8(7).u8(0).u32(0).u32(0).u32((10 * PT) as u32).u32((7 * PT) as u32);
        marks.out.u8(1).bytes(b"/Border [0 0 0]").u8(0).bytes(b"");
    })
    .pdf();
    let text = String::from_utf8_lossy(&pdf).into_owned();
    dump("engine1-empty-user-link", &pdf);
    let start = text.find("/Type /Annot").expect("an annotation");
    let annot = &text[start..start + text[start..].find("endobj").unwrap()];
    assert!(!annot.contains("/A ") && !annot.contains("/Subtype") && annot.contains("/Rect ["), "{annot}");
}

/// PAGE tag 4's whatsits (kinds 1..=5: literal, color stack, set matrix,
/// save, restore).
pub(crate) fn whatsit(marks: &mut Marks, h: i32, v: i32, body: impl FnOnce(&mut Writer)) {
    marks.count += 1;
    marks.out.u8(4).u32(h as u32).u32(v as u32);
    body(&mut marks.out);
}

/// Rules turned by \pdfsetmatrix inside \pdfsave/\pdfrestore, literals in
/// the three modes (one ending in a comment) and the default color stack
/// pushed and popped.
fn tag4_marks(marks: &mut Marks) {
    whatsit(marks, 100 * PT, 200 * PT, |w| {
        w.u8(4);
    });
    whatsit(marks, 100 * PT, 200 * PT, |w| {
        w.u8(3).bytes(b"0.866 0.5 -0.5 0.866");
    });
    marks.rule(100 * PT, 200 * PT, 50 * PT, 20 * PT);
    whatsit(marks, 100 * PT, 200 * PT, |w| {
        w.u8(3).bytes(b"2 0 0 0.5");
    });
    marks.rule(130 * PT, 260 * PT, 10 * PT, 10 * PT);
    whatsit(marks, 100 * PT, 200 * PT, |w| {
        w.u8(5);
    });
    whatsit(marks, 40 * PT, 300 * PT, |w| {
        w.u8(1).u8(0).bytes(b"0 0 1 rg 0 0 5 5 re f % a comment");
    });
    whatsit(marks, 40 * PT, 300 * PT, |w| {
        w.u8(1).u8(1).bytes(b"0.5 w");
    });
    whatsit(marks, 40 * PT, 300 * PT, |w| {
        w.u8(1).u8(2).bytes(b"[] 0 d");
    });
    whatsit(marks, 40 * PT, 320 * PT, |w| {
        w.u8(2).u32(0).u8(1).bytes(b"1 0 0 rg 1 0 0 RG");
    });
    marks.rule(40 * PT, 340 * PT, 30 * PT, 30 * PT);
    whatsit(marks, 40 * PT, 360 * PT, |w| {
        w.u8(2).u32(0).u8(2).bytes(b"");
    });
}

/// The rectangles (`re`) of a content stream, each as its corners on the
/// page, following cm, q and Q; text objects are skipped.
fn placed_rectangles(content: &str) -> Vec<[(f64, f64); 4]> {
    let mut ctm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut saved = Vec::new();
    let mut operands: Vec<f64> = Vec::new();
    let mut rectangles = Vec::new();
    let mut in_text = false;
    for line in content.lines() {
        let line = line.split('%').next().unwrap();
        for token in line.split_whitespace() {
            if in_text {
                in_text = token != "ET";
                continue;
            }
            if let Ok(number) = token.parse::<f64>() {
                operands.push(number);
                continue;
            }
            match token {
                "BT" => in_text = true,
                "q" => saved.push(ctm),
                "Q" => ctm = saved.pop().expect("a Q after its q"),
                "cm" => {
                    let m: Vec<f64> = operands[operands.len() - 6..].to_vec();
                    let c = ctm;
                    ctm = [
                        m[0] * c[0] + m[1] * c[2],
                        m[0] * c[1] + m[1] * c[3],
                        m[2] * c[0] + m[3] * c[2],
                        m[2] * c[1] + m[3] * c[3],
                        m[4] * c[0] + m[5] * c[2] + c[4],
                        m[4] * c[1] + m[5] * c[3] + c[5],
                    ];
                }
                "re" => {
                    let r: Vec<f64> = operands[operands.len() - 4..].to_vec();
                    let at = |x: f64, y: f64| (ctm[0] * x + ctm[2] * y + ctm[4], ctm[1] * x + ctm[3] * y + ctm[5]);
                    rectangles.push([at(r[0], r[1]), at(r[0] + r[2], r[1]), at(r[0], r[1] + r[3]), at(r[0] + r[2], r[1] + r[3])]);
                }
                _ => {}
            }
            operands.clear();
        }
    }
    assert!(saved.is_empty(), "q and Q balance");
    rectangles
}

/// XeTeX mode writes tag 4 with pdfTeX mode's meaning: the same rules
/// (and the literal's rectangle) land at the same place on the page, the
/// literals keep their text, a literal's comment ends with it, and the
/// color stack writes its push and pop.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_writes_tag_4_as_engine_0() {
    let mut engine_0 = Job::new(5);
    engine_0.settings(Settings::default());
    let mut marks = Marks::default();
    tag4_marks(&mut marks);
    engine_0.page(0, &marks, None);
    engine_0.render(0, 0, 1);
    let pdf_0 = String::from_utf8_lossy(&engine_0.pdf()).into_owned();
    let content_0 = pdf_0.split("stream\n").nth(1).unwrap().split("\nendstream").next().unwrap().to_owned();
    let pdf_1 = xetex_job(Settings::default(), |_| {}, tag4_marks).pdf();
    dump("engine1-tag4", &pdf_1);
    let all = readable(&pdf_1);
    let content_1 = all.split("\n%inflated\n").find(|part| part.contains(" re") && part.contains(" cm")).expect("the page's content").to_owned();
    let (rects_0, rects_1) = (placed_rectangles(&content_0), placed_rectangles(&content_1));
    // Engine 1 also has the glyphs' page: its extra rectangles are none.
    assert_eq!(rects_0.len(), 4, "{content_0}");
    assert_eq!(rects_1.len(), 4, "{content_1}");
    // From the top of each page: engine 0's is PAGE's height, engine 1's
    // xdvipdfmx's A4.
    let (height_0, height_1) = (55_206_683.0 / 65781.76, 841.89);
    for (a, b) in rects_0.iter().zip(&rects_1) {
        for (p, q) in a.iter().zip(b) {
            assert!((p.0 - q.0).abs() < 0.01 && ((height_0 - p.1) - (height_1 - q.1)).abs() < 0.01, "{a:?} vs {b:?}\n{content_1}");
        }
    }
    for text in ["0 0 1 rg 0 0 5 5 re f % a comment\n", "0.5 w", "[] 0 d", "1 0 0 rg 1 0 0 RG", "0 g 0 G"] {
        assert!(content_1.contains(text), "{text:?} in {content_1}");
    }
    let push = content_1.find("1 0 0 rg 1 0 0 RG").unwrap();
    assert!(content_1[push..].contains("0 g 0 G"), "the pop writes the stack's previous color");
}

/// \pdfsetmatrix that is not four numbers is pdfTeX's error in XeTeX mode too.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_set_matrix_needs_four_numbers() {
    let job = xetex_job(Settings::default(), |_| {}, |marks| {
        whatsit(marks, 0, 0, |w| {
            w.u8(3).bytes(b"1 0 0");
        });
    });
    assert!(matches!(job.run().pop(), Some(Err((8, _)))));
}

/// A color pushed on page 1 and never popped starts page 2 (the default
/// stack is a page-start one), also when page 2 is rendered alone.
#[test]
#[ignore = "needs TeX Live"]
fn engine_1_color_stacks_carry_to_the_next_page() {
    for first in [0, 1] {
        let mut job = xetex_job(
            Settings::default(),
            |job| {
                let mut marks = Marks::default();
                marks.rule(0, 10 * PT, 20 * PT, 20 * PT);
                job.page(1, &marks, None);
            },
            |marks| {
                whatsit(marks, 0, 0, |w| {
                    w.u8(2).u32(0).u8(1).bytes(b"0 0 1 rg 0 0 1 RG");
                });
            },
        );
        job.messages.pop();
        job.render(0, first, 2);
        let all = readable(&job.pdf());
        let second = all.split("\n%inflated\n").filter(|part| part.contains(" re f")).last().expect("page 2's content");
        let color = second.find("0 0 1 rg 0 0 1 RG").unwrap_or_else(|| panic!("{second}"));
        assert!(color < second.find(" re f").unwrap(), "{second}");
    }
}

/// One image (OBJECT 1 from blob 4) shown on a page, in pdfTeX or XeTeX
/// mode; its PDF.
pub(crate) fn one_image(xetex: bool, data: &[u8], name: &str) -> Vec<u8> {
    image_job(xetex, data, name).pdf()
}

pub(crate) fn image_job(xetex: bool, data: &[u8], name: &str) -> Job {
    let mut job = Job::new(4);
    job.blob(4, data);
    job.settings(Settings::default());
    if xetex {
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = 1;
    }
    image14(&mut job, 1, 4, name, &[], 0, 0);
    let mut marks = Marks::default();
    marks.image(0, 100 * PT, 1, 6_578_176, 6_578_176);
    job.page(0, &marks, None);
    job.render(0, 0, 1);
    job
}

/// The dictionary of stream object `number`, and its data.
pub(crate) fn stream_object(pdf: &[u8], number: usize) -> (String, Vec<u8>) {
    let head = format!("\n{number} 0 obj\n");
    let start = pdf.windows(head.len()).position(|w| w == head.as_bytes()).unwrap() + head.len();
    let body = start + pdf[start..].windows(7).position(|w| w == b"stream\n").unwrap();
    let end = body + 7 + pdf[body + 7..].windows(10).position(|w| w == b"\nendstream").unwrap();
    (String::from_utf8_lossy(&pdf[start..body]).into_owned(), pdf[body + 7..end].to_vec())
}

/// A PNG with an alpha channel: XeTeX mode Flate-compresses the samples
/// and the SMask, as the XDV driver does; pdfTeX mode writes them as
/// they are.
#[test]
fn alpha_png_samples_are_compressed_in_xetex_mode() {
    for xetex in [false, true] {
        let pdf = one_image(xetex, &fixture14("a.png"), "./a.png");
        let (dict, data) = stream_object(&pdf, 1);
        let smask: usize = dict.split("/SMask ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        let (mask_dict, mask_data) = stream_object(&pdf, smask);
        let (color, alpha) = if xetex {
            assert!(dict.contains("/Filter /FlateDecode") && mask_dict.contains("/Filter /FlateDecode"), "{dict}\n{mask_dict}");
            (crate::pdf::inflate::inflate_zlib(&data, false, 1 << 30).unwrap(), crate::pdf::inflate::inflate_zlib(&mask_data, false, 1 << 30).unwrap())
        } else {
            assert!(!dict.contains("/Filter") && !mask_dict.contains("/Filter"), "{dict}\n{mask_dict}");
            (data, mask_data)
        };
        // 2 by 2 pixels: RGB and gray.
        assert_eq!((color.len(), alpha.len()), (12, 4), "xetex {xetex}");
    }
}

/// A JPEG's dictionary has one /Length, the data's, in both modes.
#[test]
fn a_jpeg_has_one_length() {
    let jpeg = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ntpf15/a.jpg")).unwrap();
    for xetex in [false, true] {
        let pdf = one_image(xetex, &jpeg, "./a.jpg");
        let (dict, data) = stream_object(&pdf, 1);
        assert_eq!(dict.matches("/Length").count(), 1, "{dict}");
        assert!(dict.contains(&format!("/Length {}\n", jpeg.len())) && dict.contains("/Filter /DCTDecode"), "{dict}");
        assert_eq!(data, jpeg);
    }
}

/// A PDF of empty pages, each given by its own dictionary entries.
fn pages_pdf(pages: &[&str]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |out: &mut Vec<u8>, text: String| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{text}\nendobj\n", offsets.len()).as_bytes());
    };
    object(&mut out, "<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: String = (0..pages.len()).map(|i| format!("{} 0 R ", 4 + i)).collect();
    object(&mut out, format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()));
    object(&mut out, "<< /Length 0 >>\nstream\n\nendstream".into());
    for entries in pages {
        object(&mut out, format!("<< /Type /Page /Parent 2 0 R /Contents 3 0 R /Resources << >> {entries} >>"));
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes());
    out
}

/// A cropped PDF page's Form: its origin is the reference point less
/// the box's own lower left (x0, y0), each axis by its own scale; in
/// XeTeX mode (x0, y0) are taken as points (·72/72.27), in pdfTeX mode
/// as bp. A rotated page shifts as an unrotated one. Each cropped page
/// is compared with a page of the same shown size whose box is at (0, 0).
#[test]
fn a_cropped_page_is_placed_by_its_box_corner() {
    let pdf = pages_pdf(&[
        "/MediaBox [0 0 200 300]",
        "/MediaBox [0 0 400 500] /CropBox [10 20 210 320]",
        "/MediaBox [0 0 140 70] /Rotate 90",
        "/MediaBox [0 0 300 300] /CropBox [10 20 150 90] /Rotate 90",
    ]);
    let bp = |n: f64| (n * 65781.76).round() as i32;
    // (reference page, cropped page, width bp, height bp, sx, sy)
    let cases = [(1, 2, 100.0, 150.0, 0.5, 0.5), (1, 2, 100.0, 600.0, 0.5, 2.0), (3, 4, 140.0, 70.0, 2.0, 0.5)];
    for xetex in [false, true] {
        let mut job = Job::new(4);
        job.blob(4, &pdf);
        job.settings(Settings::default());
        if xetex {
            let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
            job.messages[at].1[0] = 1;
        }
        for page in 1..=4u32 {
            let mut w = Writer::default();
            w.u32(page).u8(3).bytes(b"").u32(page).u32(bp(100.0) as u32).u32(bp(100.0) as u32).u32(0);
            w.bytes(b"./p.pdf").u32(4).u32(page).u8(0).u32(0).u8(crate::pdf::image::BOX_CROP).u32(0);
            w.u32(0).u32(0).u32(0).u8(0);
            job.send(wire::OBJECT, w);
        }
        let mut marks = Marks::default();
        for (n, &(plain, cropped, width, height, ..)) in cases.iter().enumerate() {
            let v = (200 + 200 * n as i32) * PT;
            marks.image(0, v, plain, bp(width), bp(height));
            marks.image(0, v, cropped, bp(width), bp(height));
        }
        job.page(0, &marks, None);
        job.render(0, 0, 1);
        let all = readable(&job.pdf());
        let lines: Vec<&str> = all.lines().collect();
        let placed: Vec<Vec<f64>> = lines
            .windows(2)
            .filter(|pair| pair[1].ends_with(" Do") && pair[0].ends_with(" cm"))
            .map(|pair| pair[0].split_whitespace().take(6).map(|n| n.parse().unwrap()).collect())
            .collect();
        assert_eq!(placed.len(), 6, "xetex {xetex}: {all}");
        let k = if xetex { 72.0 / 72.27 } else { 1.0 };
        for (n, &(.., sx, sy)) in cases.iter().enumerate() {
            let (plain, cropped) = (&placed[2 * n], &placed[2 * n + 1]);
            assert!((cropped[0] - sx).abs() < 1e-6 && (cropped[3] - sy).abs() < 1e-6, "xetex {xetex} case {n}: {cropped:?}");
            let shift = (cropped[4] - plain[4], cropped[5] - plain[5]);
            let want = (-sx * 10.0 * k, -sy * 20.0 * k);
            assert!((shift.0 - want.0).abs() < 0.0015 && (shift.1 - want.1).abs() < 0.0015, "xetex {xetex} case {n}: {shift:?} for {want:?}");
        }
    }
}

/// XeTeX mode's image XObjects by /Filter: a PNG and its SMask
/// /FlateDecode, a JPEG /DCTDecode as it is.
#[test]
fn xetex_image_filters() {
    let pdf = one_image(true, &fixture14("a.png"), "./a.png");
    let (dict, _) = stream_object(&pdf, 1);
    let smask: usize = dict.split("/SMask ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(dict.contains("/Filter /FlateDecode") && stream_object(&pdf, smask).0.contains("/Filter /FlateDecode"), "{dict}");
    let jpeg = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ntpf15/a.jpg")).unwrap();
    let (dict, data) = stream_object(&one_image(true, &jpeg, "./a.jpg"), 1);
    assert!(dict.contains("/Filter /DCTDecode") && !dict.contains("FlateDecode"), "{dict}");
    assert_eq!(data, jpeg);
}

/// A restore without its save (a stray x:grestore). XeTeX mode drops it,
/// as the XDV driver does, so the page's q and Q stay balanced; pdfTeX
/// mode writes its Q as pdfTeX does (pdfTeX only warns "missing
/// \pdfsave"). Neither panics.
#[test]
#[ignore = "needs TeX Live"]
fn a_restore_without_a_save() {
    let stray = |marks: &mut Marks| {
        whatsit(marks, 100 * PT, 200 * PT, |w| {
            w.u8(5);
        });
        marks.rule(100 * PT, 200 * PT, 50 * PT, 20 * PT);
        whatsit(marks, 100 * PT, 200 * PT, |w| {
            w.u8(4);
        });
        whatsit(marks, 100 * PT, 200 * PT, |w| {
            w.u8(5);
        });
    };
    let depths = |content: &str| {
        let (mut depth, mut lowest) = (0i32, 0i32);
        for token in content.split_whitespace() {
            match token {
                "q" => depth += 1,
                "Q" => depth -= 1,
                _ => {}
            }
            lowest = lowest.min(depth);
        }
        (depth, lowest)
    };
    let all = readable(&xetex_job(Settings::default(), |_| {}, stray).pdf());
    let content_1 = all.split("\n%inflated\n").find(|part| part.contains(" re")).expect("the page's content").to_owned();
    assert_eq!(depths(&content_1), (0, 0), "{content_1}");
    let mut engine_0 = Job::new(5);
    engine_0.settings(Settings::default());
    let mut marks = Marks::default();
    stray(&mut marks);
    engine_0.page(0, &marks, None);
    engine_0.render(0, 0, 1);
    let pdf_0 = String::from_utf8_lossy(&engine_0.pdf()).into_owned();
    let content_0 = pdf_0.split("stream\n").nth(1).unwrap().split("\nendstream").next().unwrap().to_owned();
    assert_eq!(depths(&content_0), (-1, -1), "{content_0}");
}

/// The last reply's ERROR code, 0 for a PDF.
fn last_error(job: &Job) -> u8 {
    match job.run().pop().unwrap() {
        Err((code, _)) => code,
        Ok(_) => 0,
    }
}

/// A page, an action to it, a title, and the outlines given as
/// (number, [count, prev, next, first, last, parent]) under
/// SETTINGS' first outline `first`.
fn outline_job(first: i32, outlines: &[(u32, [i32; 6])]) -> Job {
    let mut job = Job::new(3);
    job.settings(Settings { outlines: (None, first), ..Settings::default() });
    direct(&mut job, 1, |w| {
        w.u8(1).u8(2).u8(0).u32(3).bytes(b"/Fit").u8(0);
    });
    direct(&mut job, 2, |w| {
        w.u8(0).bytes(b"A");
    });
    job.page_object(3, 1);
    for &(number, [count, prev, next, first, last, parent]) in outlines {
        let mut w = Writer::default();
        w.u32(number).u8(6).u32(1).u32(2).u32(count as u32).bytes(b"");
        for field in [prev, next, first, last, parent] {
            w.u32(field as u32);
        }
        job.send(wire::OBJECT, w);
    }
    job.page(0, &Marks::default(), None);
    job.render(0, 0, 1);
    job
}

/// Outline links that do not make a tree: a cycle through first or
/// next, a link to an outline never sent, a first outline that is none.
/// Each is a protocol error, not a stack overflow, a hang or a panic.
#[test]
fn outlines_that_are_not_a_tree_are_refused() {
    assert_eq!(last_error(&outline_job(4, &[(4, [1, 0, 5, 0, 0, 0]), (5, [0, 4, 0, 0, 0, 0])])), 0);
    for (first, outlines) in [
        (4, vec![(4, [1, 0, 0, 4, 4, 0])]),
        (4, vec![(4, [0, 0, 5, 0, 0, 0]), (5, [0, 4, 4, 0, 0, 0])]),
        (4, vec![(4, [1, 0, 0, 5, 5, 0]), (5, [1, 0, 0, 4, 4, 4])]),
        (4, vec![(4, [1, 0, 0, 50, 50, 0])]),
        (4, vec![(4, [0, 0, 50, 0, 0, 0])]),
        (99, vec![(4, [0, 0, 0, 0, 0, 0])]),
        (2, vec![(4, [0, 0, 0, 0, 0, 0])]),
    ] {
        assert_eq!(last_error(&outline_job(first, &outlines)), crate::server::code::PROTOCOL, "{first} {outlines:?}");
    }
}

/// A chain of 100,000 outlines, each the first child of the one before,
/// is written without recursion; the counts are those of an open tree.
#[test]
fn a_deep_outline_tree_is_walked_without_recursion() {
    let depth = 100_000;
    let outlines: Vec<(u32, [i32; 6])> = (0..depth)
        .map(|i| {
            let number = 4 + i;
            let child = if i + 1 < depth { number + 1 } else { 0 };
            (number as u32, [1, 0, 0, child, child, if i == 0 { 0 } else { number - 1 }])
        })
        .collect();
    let pdf = String::from_utf8_lossy(&outline_job(4, &outlines).pdf()).into_owned();
    assert!(object_text(&pdf, 4).contains(&format!("/Count {}\n", depth - 1)), "{}", object_text(&pdf, 4));
    assert!(!object_text(&pdf, (4 + depth - 1) as usize).contains("/Count"));
}

/// OBJECT numbers above 2^20 and PAGE indexes of 2^20 or more are
/// refused before the tables grow to them; a RENDER after one gives no
/// PDF of 2^20 free xref entries.
#[test]
fn wild_object_and_page_numbers_are_refused() {
    for number in [u32::MAX, 1 << 24, (1 << 20) + 1] {
        let mut job = Job::new(4);
        job.settings(Settings::default());
        let mut w = Writer::default();
        w.u32(number).u8(2);
        job.send(wire::OBJECT, w);
        job.render(0, 0, 0);
        let replies = job.run();
        assert!(matches!(replies.first(), Some(Err((code, _))) if *code == crate::server::code::PROTOCOL), "object {number}: {:?}", replies.first().map(|reply| reply.as_ref().err()));
        assert!(replies.iter().all(|reply| reply.as_ref().map_or(true, |pdf| pdf.len() < 1 << 20)), "object {number}");
    }
    for index in [u32::MAX, 1 << 24, 1 << 20] {
        let mut job = Job::new(4);
        let mut w = Writer::default();
        w.u32(index);
        job.send(wire::PAGE, w);
        assert_eq!(last_error(&job), crate::server::code::PROTOCOL, "page {index}");
    }
    let mut job = Job::new(4);
    let mut w = Writer::default();
    w.u32(1 << 20).u8(2);
    job.send(wire::OBJECT, w);
    assert!(job.run().is_empty(), "object 2^20 is still taken");
}

/// A FONT of 2048pt (2^27 sp) or more is a protocol error: TeX never
/// makes one, and the virtual-font scaling would divide by zero.
#[test]
#[ignore = "needs TeX Live"]
fn a_font_of_2048pt_is_refused() {
    let mut job = expand_job(3);
    job.render(0, 0, 1);
    assert_eq!(last_error(&job), 0);
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::FONT).unwrap();
    job.messages[at].1[12..16].copy_from_slice(&(1u32 << 27).to_le_bytes());
    assert_eq!(last_error(&job), crate::server::code::PROTOCOL);
}

/// An expanded font whose base has no resource name (its FONT read under
/// a 1.2 HELLO that came later) is a protocol error, not a panic.
#[test]
#[ignore = "needs TeX Live"]
fn an_expanded_font_needs_its_base_name() {
    let mut job = expand_job(3);
    let at = job.messages.iter().position(|(kind, _)| *kind == wire::RENDER).unwrap_or(job.messages.len());
    let mut w = Writer::default();
    w.out.extend_from_slice(wire::MAGIC);
    w.u16(1).u16(2);
    job.messages.insert(at, (wire::HELLO, w.out));
    job.render(0, 0, 1);
    assert_eq!(last_error(&job), crate::server::code::PROTOCOL);
}

/// One image, whose fonts named CMR10 the map has, as `program`.
pub(crate) fn mapped_image_job(data: &[u8], program: &[u8]) -> Job {
    let mut job = Job::new(0);
    job.blob(1, program).blob(3, data);
    job.settings(Settings::default());
    included(&mut job, 1, 3, &["CMR10"], None, None);
    let mut marks = Marks::default();
    marks.image(0, 10 * PT, 1, 6_578_176, 6_578_176);
    job.page(0, &marks, None);
    job.render(0, 0, 1);
    job
}
