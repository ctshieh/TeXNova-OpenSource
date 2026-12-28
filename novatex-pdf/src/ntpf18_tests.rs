// SPDX-License-Identifier: GPL-2.0-or-later
//! NTPF 1.8: the compress level and the PDF version of SETTINGS.

use crate::image_tests::{hicolor, page_file, png, stream};
use crate::ntpf16_tests::{bitmap_blob, error, fuzz, plain_font, send_bitmaps};
use crate::ntpf17_tests::{fake_space, objects, send_form, FormObject};
use crate::ntpf_tests::{image14, md5_hex, need, stream_object, tfm, Job, Marks, Settings, PT};
use crate::pdf::inflate::inflate_zlib;
use crate::server::{Server, Step};
use crate::wire::{self, Writer};

/// SETTINGS of a job of `minor`, with 1.8's fields if it has them.
fn settings(job: &mut Job, minor: u16, format: [u8; 3], settings: Settings<'_>) {
    let numbered = settings.numbering.is_some();
    job.settings(settings);
    let payload = &mut job.messages.last_mut().unwrap().1;
    // No numbers, no ID.
    if !numbered {
        payload.extend_from_slice(&[0; 5]);
    }
    // No banner, no producer.
    payload.extend_from_slice(&[0; 5]);
    if minor >= 8 {
        payload.extend_from_slice(&format);
    }
}

fn settings_at(job: &Job) -> usize {
    job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap()
}

const RAW: &[u8] = b"<x>the job's own data</x><x>the job's own data</x><x>the job's own data</x>";
const HEX: &[u8] = b"41414141414141414141414141414141414141414141414141414141414141414141414141414141>";

fn send_stream(job: &mut Job, number: u32, data: &[u8], attr: &[u8]) {
    let mut w = Writer::default();
    w.u32(number).u8(1).u8(1).bytes(data).u8(1).bytes(attr);
    job.send(wire::OBJECT, w);
}

/// A PDF page as picture `number`.
fn send_page(job: &mut Job, number: u32, file: &[u8]) {
    job.blob(100 + number, file);
    image14(job, number, 100 + number, "./a.pdf", &[], 0, 0);
    // 1.5's fields.
    job.messages.last_mut().unwrap().1.extend_from_slice(&[0, 0]);
}

/// Two raw streams, three forms (the second one's text has a filter's
/// name), two included pages (contents in one stream and in an array), a
/// bitmap font and a fake space, on two pages.
fn mixed_job(minor: u16, format: [u8; 3]) -> Job {
    let mut job = Job::new(minor);
    settings(&mut job, minor, format, Settings::default());
    send_stream(&mut job, 1, RAW, b"/Type /Metadata");
    send_stream(&mut job, 2, HEX, b"/Filter /ASCIIHexDecode");
    let mut inner = Marks::default();
    for index in 0..30 {
        inner.rule(index * PT, 0, PT / 2, PT);
    }
    send_form(&mut job, 3, &FormObject { index: 1, ..FormObject::default() }, &inner);
    send_form(&mut job, 4, &FormObject { index: 2, attr: b"/Filter []", ..FormObject::default() }, &inner);
    let mut short = Marks::default();
    short.rule(0, 0, PT, PT);
    send_form(&mut job, 5, &FormObject { index: 3, ..FormObject::default() }, &short);
    let content = "q 1 0 0 rg 1 1 3 3 re f Q\n".repeat(8);
    send_page(&mut job, 6, &page_file(stream("", content.as_bytes()), 3));
    let one = String::from_utf8_lossy(&page_file(stream("", content.as_bytes()), 1)).replace("[4 0 R ]", " 4 0 R  ").into_bytes();
    send_page(&mut job, 7, &one);
    let font = plain_font(5 * PT);
    job.font(1, &font, &[0, 41]).blob(2, &bitmap_blob(&[(b'A', 64, 40, 1, 40, vec![true; 64 * 40]), (b'B', 0, 0, 0, 0, Vec::new()), (b'C', 1, 1, -3, -4, vec![true])]));
    send_bitmaps(&mut job, 1, 600, 2);
    for page in 0..2 {
        let mut marks = Marks::default();
        for line in 0..20 {
            marks.text(0, line * 5 * PT, 1, &font, b"ABCABCAACBAB");
        }
        fake_space(&mut marks, 90 * PT, 95 * PT);
        for (form, inner) in [(3, &inner), (4, &inner), (5, &short)] {
            marks.form(0, 50 * PT, form, inner);
        }
        marks.image(0, 60 * PT, 6, 10 * PT, 10 * PT).image(20 * PT, 60 * PT, 7, 10 * PT, 10 * PT);
        job.page(page, &marks, None);
    }
    job
}

fn mixed(minor: u16, format: [u8; 3]) -> Vec<u8> {
    let mut job = mixed_job(minor, format);
    job.render(0, 0, 2);
    job.record(&format!("mixed-{minor}-{}-{}{}", format[0], format[1], format[2]));
    job.pdf()
}

/// `pdf` from its first object to its cross-reference table, with every
/// /FlateDecode stream unpacked: what no compress level changes. The
/// lengths written are checked and left out.
fn plain(pdf: &[u8]) -> Vec<u8> {
    let find = |from: usize, needle: &[u8]| pdf[from..].windows(needle.len()).position(|w| w == needle).map(|at| from + at);
    let mut out = Vec::new();
    let mut from = find(0, b"\n1 0 obj").unwrap();
    while let Some(start) = find(from, b">>\nstream\n") {
        let head = String::from_utf8_lossy(&pdf[from..start]).into_owned();
        let (before, length) = head.rsplit_once("/Length ").unwrap();
        let data = &pdf[start + 10..][..length.trim().parse().unwrap()];
        from = start + 10 + data.len();
        assert!(pdf[from..].starts_with(b"\nendstream\nendobj\n"));
        let filter = ["/Filter /FlateDecode ", "/Filter /FlateDecode\n"].iter().find(|filter| before.ends_with(**filter));
        out.extend_from_slice(before.strip_suffix(*filter.unwrap_or(&"")).unwrap().as_bytes());
        match filter {
            Some(_) => out.extend(inflate_zlib(data, false, 1 << 26).unwrap()),
            // A font program: its filter is not last.
            None if before.contains("/Filter /FlateDecode /Length1") => out.extend(inflate_zlib(data, false, 1 << 26).unwrap()),
            None => out.extend_from_slice(data),
        }
    }
    out.extend_from_slice(&pdf[from..find(from, b"\nxref\n").unwrap()]);
    out
}

/// The words of a content stream, with numbers as thousandths.
fn values(data: &str) -> Vec<String> {
    data.split_ascii_whitespace().map(|word| word.parse::<f64>().map_or_else(|_| word.to_owned(), |value| format!("{:.0}", value * 1000.0))).collect()
}

/// What stands between `BT` and `ET` in the first page of a job of `minor`
/// with one line of `text`.
fn line_of(minor: u16, text: &[u8]) -> String {
    let font = plain_font(5 * PT);
    let mut job = Job::new(minor);
    settings(&mut job, minor, [0, 1, 5], Settings::default());
    let boxes = (0..=255).map(|code| (code, 1, 1, 0, 0, vec![true])).collect::<Vec<_>>();
    job.font(1, &font, &[0, 41]).blob(2, &bitmap_blob(&boxes));
    send_bitmaps(&mut job, 1, 600, 2);
    let mut marks = Marks::default();
    marks.text(0, 10 * PT, 1, &font, text);
    job.page(0, &marks, None).render(0, 0, 1);
    let pdf = job.pdf();
    let at = |needle: &[u8]| pdf.windows(needle.len()).position(|w| w == needle).unwrap();
    String::from_utf8(pdf[at(b"\nBT\n") + 4..at(b"\nET\n") + 1].to_vec()).unwrap()
}

/// NTPF 1.8: strings in parentheses, escaped, or in hexadecimal where that
/// is shorter; numbers without trailing zeros. Before, neither.
#[test]
fn strings_and_numbers_are_short() {
    for (text, string) in [
        (&b"AB z~"[..], "(AB z~)"),
        (b"a(b)c\\d", "(a\\(b\\)c\\\\d)"),
        // A byte beyond ASCII takes four characters.
        (b"abc\xe9", "(abc\\351)"),
        (b"a\xe9", "<61E9>"),
        (b"ab\x0a", "(ab\\012)"),
        (b"ABCDEF\x01", "(ABCDEF\\001)"),
        (b"\x01\x7f\xff", "<017FFF>"),
    ] {
        let line = line_of(8, text);
        assert!(line.contains(string), "{string}: {line}");
        assert!(line.lines().nth(1).unwrap().split(' ').all(|word| !word.contains('.') || !word.ends_with('0')), "{line}");
    }
    let old = line_of(7, b"AB");
    assert!(old.contains("<4142>") && old.contains(".000 "), "{old}");
}

/// The cross-reference table names the place of each object.
fn check_table(pdf: &[u8]) {
    let text: String = pdf.iter().map(|&byte| char::from(byte & 0x7f)).collect();
    let table = text.rfind("\nxref\n").unwrap() + 1;
    assert!(text.ends_with(&format!("startxref\n{table}\n%%EOF\n")));
    for (number, line) in text[table..].lines().skip(2).take_while(|line| line.ends_with(' ')).enumerate().skip(1) {
        let offset: usize = line[..10].parse().unwrap();
        assert!(line.contains(" f ") || text[offset..].starts_with(&format!("{number} 0 obj\n")), "{number}");
    }
}

fn flate(pdf: &[u8]) -> usize {
    pdf.windows(12).filter(|w| *w == b"/FlateDecode").count()
}

#[test]
fn a_level_compresses_what_the_backend_makes() {
    let none = mixed(8, [0, 1, 5]);
    assert_eq!(flate(&none), 0);
    check_table(&none);
    for level in 1..=9 {
        let pdf = mixed(8, [level, 1, 5]);
        check_table(&pdf);
        assert!(pdf.len() < none.len() * 3 / 4, "{level}: {} of {}", pdf.len(), none.len());
        assert!(plain(&pdf) == plain(&none), "level {level}");
        let all = objects(&pdf);
        let packed = |found: &dyn Fn(&str, &str) -> bool| {
            let found: Vec<bool> = all.values().filter(|(text, data)| found(text, data)).map(|(text, _)| text.contains("/Filter /FlateDecode")).collect();
            assert!(!found.is_empty());
            found
        };
        // The pages, the long form, the joined contents, a character, the
        // space font's /ToUnicode.
        assert_eq!(packed(&|_, data| data.contains("/Fm1 Do")), [true, true]);
        assert_eq!(packed(&|text, _| text.contains("/Form") && text.contains("[0 0 39.851 12.951]")), [true, false, false]);
        assert_eq!(packed(&|_, data| data.matches("1 1 3 3 re").count() == 24), [true]);
        assert_eq!(packed(&|_, data| data.contains("begincmap")), [true]);
        assert_eq!(packed(&|_, data| data.contains("/W 64")), [true]);
        assert_eq!(packed(&|_, data| data.contains("/W 1\n")), [false]);
        // Copied, or too short.
        assert_eq!(packed(&|_, data| data.matches("1 1 3 3 re").count() == 8), [false]);
        assert_eq!(packed(&|_, data| data == "333 0 0 0 0 0 d1\nendstream\n"), [false]);
    }
}

/// \pdfobj stream: as sent, whatever the level.
#[test]
fn raw_streams_stay_as_sent() {
    for level in [0, 9] {
        let pdf = mixed(8, [level, 1, 7]);
        assert_eq!(stream_object(&pdf, 1), ("<< /Type /Metadata /Length 72 >>\n".to_owned().replace("72", &RAW.len().to_string()), RAW.to_vec()));
        assert_eq!(stream_object(&pdf, 2), (format!("<< /Filter /ASCIIHexDecode /Length {} >>\n", HEX.len()), HEX.to_vec()));
        // Nor a second filter for a form with one.
        assert_eq!(stream_object(&pdf, 4).0.matches("/Filter").count(), 1);
        // No stream has two.
        assert!(objects(&pdf).values().all(|(text, _)| text.matches("/Filter").count() <= 1));
    }
}

/// A picture's attr with a filter: the joined contents get no second one.
#[test]
fn an_included_page_with_a_filter_in_its_attr() {
    let content = "q 1 0 0 rg 1 1 3 3 re f Q\n".repeat(8);
    let run = |attr: &[u8]| {
        let mut job = Job::new(8);
        settings(&mut job, 8, [9, 1, 5], Settings::default());
        send_page(&mut job, 1, &page_file(stream("", content.as_bytes()), 3));
        let payload = &mut job.messages.last_mut().unwrap().1;
        payload.splice(5..9, [&(attr.len() as u32).to_le_bytes(), attr].concat());
        let mut marks = Marks::default();
        marks.image(0, 60 * PT, 1, 10 * PT, 10 * PT);
        job.page(0, &marks, None).render(0, 0, 1);
        stream_object(&job.pdf(), 1).0
    };
    assert!(run(b"/A 1").contains("/Filter /FlateDecode"));
    let head = run(b"/Filter []");
    assert!(head.matches("/Filter").count() == 1 && !head.contains("/FlateDecode"), "{head}");
}

/// A job of one PNG; `format` counts from 1.8.
fn png_job(minor: u16, format: [u8; 3], file: &[u8], high: bool, attr: &[u8]) -> Job {
    let mut job = Job::new(minor);
    settings(&mut job, minor, format, Settings::default());
    if high {
        hicolor(&mut job);
    }
    send_page(&mut job, 1, file);
    job.messages.last_mut().unwrap().1.splice(5..9, [&(attr.len() as u32).to_le_bytes(), attr].concat());
    let mut marks = Marks::default();
    marks.image(0, 60 * PT, 1, 10 * PT, 10 * PT);
    job.page(0, &marks, None).render(0, 0, 1);
    job
}

/// What `pngs` gives: a name, the file, and how many of its streams a
/// level compresses (samples, alpha channel or palette).
type Png = (&'static str, Vec<u8>, usize);

/// PNGs that are unpacked: with an alpha channel, of 16 bits, interlaced,
/// with a palette or a transparent color. 40 by 40 pixels of few colors.
fn pngs() -> Vec<Png> {
    let file = |depth: u8, color: u8, interlace: u8, more: &[(&[u8; 4], &[u8])]| {
        let bits = usize::from(depth) * [1, 0, 3, 1, 2, 0, 4][usize::from(color)];
        let passes: &[(u32, u32, u32, u32)] =
            if interlace == 1 { &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)] } else { &[(0, 0, 1, 1)] };
        let mut raw = Vec::new();
        for &(x, y, dx, dy) in passes {
            for row in 0..(40 - y).div_ceil(dy) {
                raw.push(0);
                raw.extend((0..((40 - x).div_ceil(dx) as usize * bits).div_ceil(8)).map(|at| (at / 16 * 3 + row as usize / 8) as u8));
            }
        }
        png((40, 40), depth, color, interlace, more, &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6))
    };
    let palette: Vec<u8> = (0..=255).flat_map(|index| [index / 32, 0, 255]).collect();
    vec![
        ("rgba", file(8, 6, 0, &[]), 2),
        ("gray and alpha", file(8, 4, 0, &[]), 2),
        ("rgba 16", file(16, 6, 0, &[]), 2),
        ("gray and alpha 16", file(16, 4, 0, &[]), 2),
        ("rgb 16", file(16, 2, 0, &[]), 1),
        ("rgb interlaced", file(8, 2, 1, &[]), 1),
        ("rgba interlaced", file(8, 6, 1, &[]), 2),
        ("palette", file(8, 3, 0, &[(b"PLTE", &palette)]), 2),
        ("transparent", file(8, 3, 0, &[(b"PLTE", &palette), (b"tRNS", &[0, 9])]), 2),
        ("transparent gray", file(8, 0, 0, &[(b"tRNS", &[0, 1])]), 2),
    ]
}

/// The samples the backend unpacks are compressed as pdfTeX does it: plain
/// Flate, for the picture, its alpha channel and its palette.
#[test]
fn unpacked_pictures_follow_the_level() {
    for (name, file, count) in pngs() {
        for high in [false, true] {
            let pdf = |minor, level| png_job(minor, [level, 1, 5], &file, high, b"").pdf();
            let (old, none) = (pdf(7, 0), pdf(8, 0));
            let copied = flate(&none);
            assert!(old == none, "{name}");
            // hicolor copies a 16-bit RGB as it is.
            assert_eq!(copied, usize::from(name == "rgb 16" && high), "{name}");
            for level in [1, 9] {
                let best = pdf(8, level);
                check_table(&best);
                if copied == 1 {
                    assert!(best == none);
                    continue;
                }
                assert_eq!(flate(&best), count, "{name} {high} {level}");
                assert!(plain(&best) == plain(&none), "{name} {high} {level}");
                assert!(!best.windows(12).any(|w| w == b"/DecodeParms"));
            }
        }
    }
}

/// Levels above 6 are 6 for a picture's samples and its alpha channel;
/// lower ones are as given.
#[test]
fn pictures_are_compressed_at_level_6_at_most() {
    // Text-like rows, for which every level finds something else.
    let mut state = 1u32;
    let mut raw = Vec::new();
    for _ in 0..200 {
        raw.push(0);
        for _ in 0..100 {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            raw.extend_from_slice(&b"the quick brown fox jumps over a lazy dog, again"[(state >> 16) as usize % 11 * 4..][..8]);
        }
    }
    let file = png((200, 200), 8, 6, 0, &[], &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
    let pdf = |level| png_job(8, [level, 1, 5], &file, false, b"").pdf();
    let six = pdf(6);
    // The page's own content is too short to be compressed.
    assert_eq!(flate(&six), 2);
    for level in 7..=9 {
        assert!(pdf(level) == six, "{level}");
    }
    let lower: Vec<Vec<u8>> = (1..=5).map(pdf).collect();
    assert!(lower[0].len() > six.len() && lower.iter().all(|pdf| *pdf != six));
    // Compressing at 9 would give other bytes.
    let written = stream_object(&six, 1).1;
    let samples = inflate_zlib(&written, false, 1 << 20).unwrap();
    assert!(miniz_oxide::deflate::compress_to_vec_zlib(&samples, 9) != written);
}

/// A part that would get longer stays as it is, also from what was kept,
/// and an attr with a filter gets no second one.
#[test]
fn pictures_that_do_not_shrink_stay() {
    let mut state = 1u32;
    let mut noise = |alpha: bool| -> Vec<u8> {
        let mut raw = Vec::new();
        for _ in 0..40 {
            raw.push(0);
            for at in 0..160 {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                raw.push(if (at % 4 == 3) == alpha { (state >> 16) as u8 } else { 7 });
            }
        }
        png((40, 40), 8, 6, 0, &[], &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6))
    };
    for file in [noise(true), noise(false)] {
        let (mut job, none) = (png_job(8, [9, 1, 5], &file, false, b""), png_job(8, [0, 1, 5], &file, false, b"").pdf());
        job.render(0, 0, 1);
        let both: Vec<_> = job.run().into_iter().map(Result::unwrap).collect();
        assert_eq!(flate(&both[0]), 1);
        assert!(plain(&both[0]) == plain(&none) && both[0] == both[1]);
    }
    for attr in [&b"/Filter []"[..], b"/F#69lter []", b"/#46#69#6c#74er []", b"/Decode#50arms []"] {
        assert_eq!(flate(&png_job(8, [9, 1, 5], &pngs()[0].1, false, attr).pdf()), 0);
    }
    // Not an escape, so another name.
    assert_eq!(flate(&png_job(8, [9, 1, 5], &pngs()[0].1, false, b"/F#6 /#zz /A#").pdf()), 2);
}

/// Pictures kept by a server: by file, \pdfimagehicolor and level, and not
/// after the file has gone.
#[test]
fn kept_pictures_change_nothing() {
    let pngs = pngs();
    let mut server = Server::new();
    for round in 0..3 {
        for (name, file, _) in &pngs {
            for (high, level) in [(false, 9), (true, 9), (true, 9), (true, 1), (false, 0)] {
                let job = png_job(8, [level, 1, 5], file, high, b"");
                let want = job.pdf();
                for (kind, payload) in job.messages {
                    if let Step::Reply(kind, reply) = server.handle(kind, payload) {
                        assert!(kind != wire::ERROR);
                        assert!(kind != wire::DONE || reply[5..][..want.len()] == want, "{round} {name}");
                    }
                }
            }
        }
    }
}

/// The samples of one picture have to fit under the ceiling, and what is
/// written.
#[test]
fn a_picture_under_the_ceiling() {
    for (name, file, _) in pngs() {
        let mut job = png_job(8, [9, 1, 5], &file, false, b"");
        let pdf = job.pdf();
        let run = |job: &Job, most: usize| job.run_on(Server::with_max_pdf(Some(most as u64)));
        let none = png_job(8, [0, 1, 5], &file, false, b"").pdf();
        assert!(run(&job, none.len()) == [Ok(pdf.clone())], "{name}");
        // 40 by 40 samples of one byte at least.
        for most in [pdf.len() - 1, 1599, 200, 20] {
            assert_eq!(run(&job, most), [Err((6, Vec::new()))], "{name} {most}");
        }
        job.render(0, 0, 1);
        fuzz(&job, 60);
    }
}

/// A small file of a large picture is refused before it is unpacked: the
/// data here is none, which would be another error.
#[test]
fn a_large_picture_is_refused_at_once() {
    for interlace in [0, 1] {
        let file = png((20_000, 25_000), 8, 6, interlace, &[], &vec![0; 2_000_000]);
        for (minor, level) in [(7, 0), (8, 0), (8, 9)] {
            let run = |most: u64| png_job(minor, [level, 1, 5], &file, false, b"").run_on(Server::with_max_pdf(Some(most))).pop().unwrap();
            assert_eq!(run(1 << 30), Err((6, Vec::new())), "{interlace} {level}");
            assert_eq!(run(50 << 20), Err((6, Vec::new())));
        }
    }
    // Interlaced, 16 bits: put together at 8 bytes a pixel, written at 4.
    let file = png((1000, 1000), 16, 6, 1, &[], &vec![0; 10_000]);
    let run = |most: u64| png_job(8, [9, 1, 5], &file, false, b"").run_on(Server::with_max_pdf(Some(most))).pop().unwrap();
    assert_eq!(run(7_900_000), Err((6, Vec::new())));
    assert_eq!(run(8_100_000).unwrap_err().0, 9);
}

/// All pictures of a render together may unpack to 16 times the ceiling, and
/// each file counts once, kept from an earlier render or not.
#[test]
fn the_pictures_of_a_render_share_a_budget() {
    // 1 MB each.
    let raw = miniz_oxide::deflate::compress_to_vec_zlib(&vec![0; 500 * 2001], 1);
    let job = |files: u32, pages: u32| {
        let mut job = Job::new(8);
        settings(&mut job, 8, [9, 1, 5], Settings::default());
        for number in 1..=pages {
            let file = (number - 1) % files + 1;
            send_page(&mut job, number, &png((500, 500), 8, 6, 0, &[(b"tEXt", &[file as u8])], &raw));
            let mut marks = Marks::default();
            marks.image(0, 60 * PT, number as i32, 10 * PT, 10 * PT);
            job.page(number - 1, &marks, None);
        }
        job.render(0, 0, 1).render(0, 0, pages - 1).render(0, pages - 1, pages).render(0, 0, pages).render(0, 0, pages);
        job
    };
    let run = |job: &Job, most: u64| job.run_on(Server::with_max_pdf(Some(most)));
    let replies = run(&job(17, 17), 1_070_000);
    assert!(replies.iter().all(|reply| reply.as_ref().is_ok_and(|pdf| pdf.len() < 100_000)));
    let replies = run(&job(17, 17), 1_050_000);
    assert!(replies[..3].iter().all(Result::is_ok));
    assert_eq!(replies[3..], [Err((6, Vec::new())), Err((6, Vec::new()))]);
    // One alone over the ceiling.
    assert!(run(&job(2, 2), 990_000).iter().all(|reply| *reply == Err((6, Vec::new()))));
}

/// One file sent once and used by many objects is unpacked, and counts, once.
#[test]
fn a_picture_used_again_counts_once() {
    let raw = miniz_oxide::deflate::compress_to_vec_zlib(&vec![0; 500 * 2001], 1);
    let mut job = png_job(8, [9, 1, 5], &png((500, 500), 8, 6, 0, &[], &raw), false, b"");
    let object = job.messages.iter().rfind(|(kind, _)| *kind == wire::OBJECT).unwrap().1.clone();
    let mut marks = Marks::default();
    for number in 1..=40u32 {
        let mut object = object.clone();
        object[..4].copy_from_slice(&number.to_le_bytes());
        job.messages.push((wire::OBJECT, object));
        marks.image(0, 60 * PT, number as i32, 10 * PT, 10 * PT);
    }
    job.page(0, &marks, None).render(0, 0, 1).render(0, 0, 1);
    let replies = job.run_on(Server::with_max_pdf(Some(1_050_000)));
    for reply in &replies[replies.len() - 2..] {
        assert_eq!(flate(reply.as_ref().unwrap()) / 80, 1);
    }
}

/// Joined contents of included pages: at level 0 they are written as long
/// as they are; else each page has the ceiling and all together the budget.
#[test]
fn joined_contents_share_the_ceiling() {
    // 2 MB each.
    let page = page_file(stream("/Filter /FlateDecode", &miniz_oxide::deflate::compress_to_vec_zlib(&vec![b' '; 1_000_000], 9)), 2);
    let run = |level, pages: u32, most: u64| {
        let mut job = Job::new(8);
        settings(&mut job, 8, [level, 1, 5], Settings::default());
        let mut marks = Marks::default();
        for number in 1..=pages {
            send_page(&mut job, number, &page);
            marks.image(0, 60 * PT, number as i32, 10 * PT, 10 * PT);
        }
        job.page(0, &marks, None).render(0, 0, 1);
        job.run_on(Server::with_max_pdf(Some(most))).pop().unwrap().map(|_| ())
    };
    let refused = Err((6, Vec::new()));
    assert_eq!([run(0, 3, 6_100_000), run(0, 3, 5_900_000)], [Ok(()), refused.clone()]);
    assert_eq!([run(9, 3, 2_100_000), run(9, 3, 1_900_000)], [Ok(()), refused.clone()]);
    assert_eq!([run(9, 17, 2_150_000), run(9, 17, 2_100_000)], [Ok(()), refused]);
}

/// Below PDF 1.5 no 16-bit samples, below 1.4 no alpha channel, as pdfTeX
/// of TeX Live 2026 writes them.
#[test]
fn old_versions_have_no_wide_samples_and_no_alpha() {
    let pngs = pngs();
    let head = |pdf: &[u8]| {
        let head = stream_object(pdf, 1).0;
        (head.contains("/BitsPerComponent 16"), head.contains("/SMask"))
    };
    let mut server = Server::new();
    for name in ["rgba 16", "gray and alpha 16", "rgb 16", "rgba", "transparent"] {
        let file = &pngs.iter().find(|png| png.0 == name).unwrap().1;
        let (wide, alpha) = (name.ends_with("16"), name != "rgb 16");
        let samples = |pdf: &[u8]| {
            let (head, data) = stream_object(pdf, 1);
            if head.contains("/FlateDecode") { inflate_zlib(&data, false, 1 << 20).unwrap() } else { data }
        };
        for high in [false, true] {
            for level in [0, 9] {
                // One server: what it keeps is kept by version too.
                let mut run = |major, minor| {
                    let job = png_job(8, [level, major, minor], file, high, b"");
                    let pdf = job.pdf();
                    for (kind, payload) in job.messages {
                        if let Step::Reply(wire::DONE, reply) = server.handle(kind, payload) {
                            assert!(reply[5..][..pdf.len()] == pdf);
                        }
                    }
                    pdf
                };
                for (major, minor) in [(1, 5), (2, 0)] {
                    assert_eq!(head(&run(major, minor)), (wide && high, alpha), "{name}");
                }
                assert_eq!(head(&run(1, 4)), (false, alpha), "{name}");
                let old = run(1, 3);
                assert_eq!(head(&old), (false, false), "{name}");
                check_table(&old);
                assert!(samples(&old) == samples(&run(1, 4)));
            }
        }
    }
}

/// `last` has the limit of the other numbers, in every minor version.
#[test]
fn a_last_number_above_the_limit() {
    for (minor, xetex) in [(1, false), (7, false), (8, false), (8, true)] {
        let run = |last| {
            let mut job = Job::new(minor);
            settings(&mut job, minor, [0, 1, 5], Settings { numbering: Some((last, None)), ..Settings::default() });
            let at = settings_at(&job);
            job.messages[at].1[0] = u8::from(xetex);
            job.render(0, 0, 1);
            job
        };
        for last in [(1 << 20) + 1, 20_000_000, u32::MAX] {
            assert_eq!(error(&run(last)), (14, format!("last number {last} is above 1048576")));
        }
        // The largest one: nothing about it.
        assert!(!matches!(run(1 << 20).run().pop(), Some(Err((_, fields))) if fields.concat().contains("last number")));
    }
}

/// A form whose height and depth are together too large for TeX.
#[test]
fn a_form_of_the_largest_size() {
    let mut inner = Marks::default();
    inner.rule(0, 0, PT, PT);
    for size in [[i32::MAX; 3], [i32::MIN; 3], [0, i32::MAX, 1], [0, -1, i32::MIN]] {
        for minor in [7, 8] {
            let mut job = Job::new(minor);
            settings(&mut job, minor, [9, 1, 5], Settings::default());
            send_form(&mut job, 1, &FormObject { size, ..FormObject::default() }, &inner);
            let mut marks = Marks::default();
            marks.form(0, 50 * PT, 1, &inner);
            job.page(0, &marks, None).render(0, 0, 1);
            assert!(job.run().pop().unwrap().is_ok(), "{size:?}");
        }
    }
}

/// Timing (not a check) of the PNG that PNG_FILE names, with the first and
/// later renders.
#[test]
#[ignore = "needs TeX Live; a timing"]
fn picture_cost() {
    let Some(file) = std::env::var_os("PNG_FILE") else { return };
    let file = std::fs::read(file).unwrap();
    for level in [0, 1, 6, 9] {
        let mut job = png_job(8, [level, 1, 5], &file, false, b"");
        job.record(&format!("picture-{level}"));
        let render = job.messages.pop().unwrap();
        let mut server = Server::new();
        for (kind, payload) in job.messages {
            server.handle(kind, payload);
        }
        let mut times = Vec::new();
        let mut size = 0;
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let Step::Reply(wire::DONE, reply) = server.handle(render.0, render.1.clone()) else { panic!("no PDF") };
            size = reply.len();
            times.push(format!("{:.1}", start.elapsed().as_secs_f64() * 1000.0));
        }
        eprintln!("level {level}: {} ms, {size} bytes", times.join(" "));
    }
}

/// A job that numbers its objects as pdfTeX does: contents, resources of a
/// form and the pages' group under the job's numbers.
#[test]
fn a_numbered_job_follows_the_fields() {
    let run = |minor, format| {
        let mut job = Job::new(minor);
        settings(&mut job, minor, format, Settings { numbering: Some((12, Some(b"[<00> <00>]"))), ..Settings::default() });
        send_stream(&mut job, 1, RAW, b"");
        let mut inner = Marks::default();
        for index in 0..30 {
            inner.rule(index * PT, 0, PT / 2, PT);
        }
        send_form(&mut job, 2, &FormObject { number: 5, ..FormObject::default() }, &inner);
        send_page(&mut job, 3, &page_file(stream("", &b"0 0 1 rg 1 1 3 3 re f\n".repeat(8)), 3));
        job.page_object(4, 1).page_object(9, 2);
        for (index, numbers) in [(0, (6, 7, Some(8))), (1, (10, 11, None))] {
            let mut marks = Marks::default();
            for line in 0..20 {
                marks.rule(0, line * 5 * PT, 90 * PT, PT);
            }
            marks.form(0, 50 * PT, 2, &inner).image(0, 60 * PT, 3, 10 * PT, 10 * PT);
            job.page(index, &marks, Some(numbers));
            // 1.4: the alpha group.
            job.messages.last_mut().unwrap().1.extend_from_slice(&[12, 0, 0, 0, 0, 0, 0, 0]);
        }
        job.render(0, 0, 2);
        job.record(&format!("numbered-{minor}-{}", format[0]));
        job.pdf()
    };
    let (old, none, best) = (run(7, [0; 3]), run(8, [0, 1, 5]), run(8, [9, 1, 5]));
    // The same objects under the same numbers; 1.8's contents have the
    // short form of numbers.
    let (old, short) = (objects(&old), objects(&none));
    assert!(old.keys().eq(short.keys()));
    for (number, (_, data)) in &old {
        assert_eq!(values(data), values(&short[number].1), "{number}");
    }
    check_table(&best);
    assert!(plain(&best) == plain(&none));
    let all = objects(&best);
    assert!(all[&2].0.contains("/Resources 5 0 R") && all[&4].0.contains("/Group 12 0 R /Resources 6 0 R /Contents 7 0 R"), "{all:?}");
    let packed: Vec<usize> = all.iter().filter(|(_, (text, _))| text.contains("/FlateDecode")).map(|(number, _)| *number).collect();
    assert_eq!(packed, [2, 3, 7, 11]);
}

#[test]
fn the_header_is_the_jobs_version() {
    let base = mixed(8, [9, 1, 5]);
    for (version, text) in [([1, 4], "1.4"), ([1, 7], "1.7"), ([2, 0], "2.0"), ([1, 0], "1.0"), ([9, 9], "9.9")] {
        let pdf = mixed(8, [9, version[0], version[1]]);
        assert!(pdf.starts_with(format!("%PDF-{text}\n%\u{0}").trim_end_matches('\u{0}').as_bytes()));
        assert!(pdf[8..] == base[8..], "{text}");
    }
}

/// Jobs of 1.7: the bytes of the 1.7 backend, and nothing read of 1.8.
#[test]
fn a_job_of_1_7_is_as_before() {
    let pdf = mixed(7, [0; 3]);
    assert!(pdf.starts_with(b"%PDF-1.5\n"));
    assert_eq!(md5_hex(&pdf), "7901e92c7a38d84f90e67c978ddbc3b7");
    // Its Type 3 characters were compressed at every level.
    assert!(flate(&pdf) > 0);
    let mut job = mixed_job(7, [0; 3]);
    let at = settings_at(&job);
    job.messages[at].1.extend_from_slice(&[10, 0, 99]);
    job.render(0, 0, 2);
    assert!(job.pdf() == pdf);
}

#[test]
fn values_out_of_range_are_errors() {
    for xetex in [false, true] {
        let run = |format: [u8; 3]| {
            let mut job = mixed_job(8, format);
            let at = settings_at(&job);
            job.messages[at].1[0] = u8::from(xetex);
            job.render(0, 0, 2);
            job
        };
        for format in [[10, 1, 5], [255, 1, 5], [0, 0, 5], [0, 10, 0], [0, 1, 10], [9, 255, 255]] {
            assert_eq!(error(&run(format)).0, 14, "{format:?}");
        }
        for format in [[0, 1, 0], [9, 9, 9]] {
            assert!(run(format).run().pop().unwrap().is_ok(), "{format:?}");
        }
    }
}

/// Each of 1.8's fields, and 1.1's and 1.4's before them, is required.
#[test]
fn a_truncated_settings_is_an_error() {
    let whole = mixed_job(8, [9, 1, 7]);
    let at = settings_at(&whole);
    for missing in 1..=13 {
        let mut job = mixed_job(8, [9, 1, 7]);
        let length = whole.messages[at].1.len();
        job.messages[at].1.truncate(length - missing);
        job.render(0, 0, 2);
        assert_eq!(error(&job).0, 14, "{missing}");
    }
}

/// XeTeX mode writes the same file whatever the fields are.
#[test]
fn xetex_mode_ignores_the_fields() {
    let run = |minor, format| {
        let mut job = Job::new(minor);
        settings(&mut job, minor, format, Settings::default());
        let at = settings_at(&job);
        job.messages[at].1[0] = 1;
        send_stream(&mut job, 1, RAW, b"/Type /Metadata");
        let mut marks = Marks::default();
        for line in 0..20 {
            marks.rule(0, line * 5 * PT, 90 * PT, PT);
        }
        job.page(0, &marks, None);
        job.render(0, 0, 1).render(1, 0, 1);
        job.run().into_iter().map(Result::unwrap).collect::<Vec<_>>()
    };
    let before = run(7, [0; 3]);
    assert!(before[0].starts_with(b"%PDF-1.7\n"));
    for format in [[0, 1, 4], [9, 2, 0]] {
        assert!(run(8, format) == before);
    }
}

/// pdf:majorversion and pdf:minorversion, as xdvipdfmx of TeX Live 2026
/// reads them; what it writes for 1.4 and for versions it does not know is
/// not done.
#[test]
fn version_specials_in_xetex_mode() {
    let run = |minor, first: &[&str], second: &[&str], range: (u32, u32)| {
        let mut job = Job::new(minor);
        settings(&mut job, minor, [9, 1, 5], Settings::default());
        let at = settings_at(&job);
        job.messages[at].1[0] = 1;
        for (index, specials) in [first, second].into_iter().enumerate() {
            let mut marks = Marks::default();
            marks.rule(0, 5 * PT, 90 * PT, PT);
            for special in specials {
                marks.special(special.as_bytes());
            }
            job.page(index as u32, &marks, None);
        }
        job.render(0, range.0, range.1);
        job.pdf()
    };
    let base = run(8, &[], &[], (0, 2));
    assert!(base == run(7, &[], &[], (0, 2)) && base.starts_with(b"%PDF-1.7\n"));
    for (specials, version) in [
        (&["pdf:majorversion 2", "pdf:minorversion 0"][..], "2.0"),
        (&["pdf:minorversion 5", "pdf:minorversion 6"], "1.6"),
        (&[" pdf: minorversion =5.9 x"], "1.5"),
        (&["pdf:minorversion +05"], "1.5"),
        (&["pdf:minorversion 6", "pdf:minorversion x", "pdf:minorversion"], "1.6"),
        (&["pdf:majorversion 2", "pdf:minorversion 0", "pdf:minorversion 5", "pdf:majorversion 1"], "1.5"),
        (&["pdf:minorversion5", "pdf:MinorVersion 5", "x:minorversion 5", "pdf:"], "1.7"),
        (&["pdf:minorversion 4"], "1.7"),
        (&["pdf:majorversion 2"], "1.7"),
        (&["pdf:majorversion 3", "pdf:minorversion 0"], "1.7"),
        (&["pdf:minorversion 261"], "1.7"),
        (&["pdf:minorversion 99999999999999999999"], "1.7"),
    ] {
        let pdf = run(8, specials, &[], (0, 2));
        assert_eq!(String::from_utf8_lossy(&pdf[..8]), format!("%PDF-{version}"), "{specials:?}");
        assert!(pdf[8..] == base[8..], "{specials:?}");
        assert!(run(7, specials, &[], (0, 2)) == base);
    }
    assert!(run(8, &[], &["pdf:minorversion 5"], (0, 2)) == base);
    assert!(run(8, &["pdf:minorversion 5"], &[], (1, 2)).starts_with(b"%PDF-1.5\n"));
}

/// Mode 1 and a range of a preview follow the fields too.
#[test]
fn other_renders_follow_the_fields() {
    let run = |level| {
        let mut job = mixed_job(8, [level, 2, 0]);
        let mut w = Writer::default();
        w.u8(0).u32(1).u32(2).u8(0).u8(1);
        job.send(wire::RENDER, w);
        job.render(1, 0, 2);
        job.run().into_iter().map(|pdf| pdf.unwrap()).collect::<Vec<_>>()
    };
    for (none, best) in run(0).iter().zip(&run(9)) {
        assert!(none.starts_with(b"%PDF-2.0\n") && best.starts_with(b"%PDF-2.0\n"));
        assert_eq!(flate(none), 0);
        assert!(flate(best) > 0 && plain(best) == plain(none));
    }
}

/// What earlier renders compressed is used again, for its data and level
/// only: a server's later renders are those of a new one.
#[test]
fn kept_streams_change_nothing() {
    let mut server = Server::new();
    let mut render = |mut job: Job| {
        job.render(0, 0, 2);
        let mut last = None;
        for (kind, payload) in job.messages {
            if let Step::Reply(wire::DONE, reply) = server.handle(kind, payload) {
                last = Some(reply[5..][..u32::from_le_bytes(reply[1..5].try_into().unwrap()) as usize].to_vec());
            }
        }
        last.unwrap()
    };
    for level in [9, 9, 1, 0, 1] {
        assert!(render(mixed_job(8, [level, 1, 5])) == mixed(8, [level, 1, 5]), "{level}");
        assert!(render(mixed_job(7, [0; 3])) == mixed(7, [0; 3]));
    }
}

/// The ceiling is for the bytes written.
#[test]
fn the_ceiling_counts_compressed_bytes() {
    let mut job = mixed_job(8, [9, 1, 5]);
    job.render(0, 0, 2);
    let pdf = job.pdf();
    let run = |most: usize| job.run_on(Server::with_max_pdf(Some(most as u64))).pop().unwrap();
    assert!(run(pdf.len()) == Ok(pdf.clone()));
    for most in [pdf.len() - 1, pdf.len() / 2, 100, 1] {
        assert_eq!(run(most), Err((6, Vec::new())), "{most}");
    }
}

#[test]
fn damaged_jobs_do_not_panic() {
    let mut job = mixed_job(8, [9, 2, 0]);
    job.render(0, 0, 2);
    fuzz(&job, 600);
}

/// cmr10 through the map with \pdfgentounicode: the program and
/// /ToUnicode by the level.
#[test]
#[ignore = "needs TeX Live"]
fn tounicode_and_fonts_follow_the_level() {
    let r10 = tfm("cmr10", None);
    let run = |minor, level| {
        let mut job = Job::new(minor);
        job.blob(1, &need("cmr10.pfb"));
        let pairs: Vec<(Vec<u8>, Vec<u8>)> = (b'A'..=b'Z').map(|code| (vec![code], format!("{code:04X}").into_bytes())).collect();
        settings(&mut job, minor, [level, 1, 5], Settings { gen_to_unicode: true, glyph_unicode: &pairs, ..Settings::default() });
        job.font(1, &r10, &[0, 1]);
        job.type1(1, 1, None, Some("cmr10"), false, b"\0\0");
        let mut marks = Marks::default();
        for line in 1..9 {
            marks.text(0, line * 10 * PT, 1, &r10, b"HAMBURG");
        }
        job.page(0, &marks, None);
        job.render(0, 0, 1).render(1, 0, 1);
        job.record(&format!("tounicode-{minor}-{level}"));
        job.run().into_iter().map(Result::unwrap).collect::<Vec<_>>()
    };
    let (old, none, best) = (run(7, 0), run(8, 0), run(8, 9));
    for (none, best) in none.iter().zip(&best) {
        assert_eq!(flate(none), 1);
        assert!(plain(none) == plain(best));
    }
    assert_eq!(flate(&best[0]), 3);
    let program = |pdf: &[u8]| {
        let number = *objects(pdf).iter().find(|(_, (text, _))| text.contains("/Length1")).unwrap().0;
        stream_object(pdf, number)
    };
    // At level 0 a program is as 1.7 wrote it; else smaller, and the same.
    let (kept, small) = (program(&none[0]), program(&best[0]));
    assert!(program(&old[0]) == kept);
    assert!(small.1.len() < kept.1.len(), "{} of {}", small.1.len(), kept.1.len());
    assert!(inflate_zlib(&small.1, false, 1 << 26).unwrap() == inflate_zlib(&kept.1, false, 1 << 26).unwrap());
}

/// Timing (not a check): RENDER of whole jobs of 4 and 320 pages and of
/// one page, at levels 0, 1, 6 and 9.
/// `cargo test --release -- --ignored level_cost --nocapture`
#[test]
#[ignore = "needs TeX Live; a timing"]
fn level_cost() {
    let r10 = tfm("cmr10", None);
    let mut state = 1u32;
    let mut random = |below: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) % below
    };
    let letters = b"eeeeeeeeeeeetttttttttaaaaaaaaooooooooiiiiiiinnnnnnnsssssshhhhhhrrrrrrddddllllcccuuummmwwffggyyppbbvk";
    let words: Vec<Vec<u8>> = (0..3000).map(|_| (0..2 + random(9)).map(|_| letters[random(100) as usize]).collect()).collect();
    for count in [4u32, 320] {
        let pages: Vec<Marks> = (0..count)
            .map(|_| {
                let mut marks = Marks::default();
                for line in 1..46 {
                    let (mut h, gap) = (0, 3 * PT + random(PT as u32) as i32);
                    while h < 330 * PT {
                        h = marks.text(h, 12 * line * PT, 1, &r10, &words[random(3000) as usize]) + gap;
                    }
                }
                marks
            })
            .collect();
        for level in [0, 1, 6, 9] {
            let mut job = Job::new(8);
            job.blob(1, &need("cmr10.pfb"));
            settings(&mut job, 8, [level, 1, 5], Settings::default());
            job.font(1, &r10, &[0, 1]);
            job.type1(1, 1, None, Some("cmr10"), false, b"\0\0");
            for (index, marks) in pages.iter().enumerate() {
                job.page(index as u32, marks, None);
            }
            job.render(0, 0, count).record(&format!("text-{count}-{level}"));
            job.messages.pop();
            let mut server = Server::new();
            for (kind, payload) in &job.messages {
                server.handle(*kind, payload.clone());
            }
            for (first, end) in [(2, 3), (0, count)] {
                let mut render = Writer::default();
                render.u8(0).u32(first).u32(end).u8(0).u8(u8::from(first > 0));
                let (mut first_time, mut best, mut size) = (None, f64::MAX, 0);
                for _ in 0..9 {
                    let start = std::time::Instant::now();
                    match server.handle(wire::RENDER, render.out.clone()) {
                        Step::Reply(wire::DONE, reply) => size = reply.len(),
                        _ => panic!("no PDF"),
                    }
                    let time = start.elapsed().as_secs_f64() * 1000.0;
                    first_time.get_or_insert(time);
                    best = best.min(time);
                }
                eprintln!("{count} pages, {first}..{end}, level {level}: {:.2} ms, again {best:.2} ms, {size} bytes", first_time.unwrap());
            }
        }
    }
}

/// Jobs of one server with the same Type 1 program: each PDF is a new
/// server's, whatever the level before it was and whichever code showed a
/// glyph that the program's own encoding has twice (cmr10's Gamma, 0 and 161).
#[test]
#[ignore = "needs TeX Live"]
fn a_program_kept_does_not_change_the_next_pdf() {
    let font = plain_font(5 * PT);
    let job = |text: &[u8], level: u8, whole: bool, first: bool| {
        let mut job = Job::new(8);
        if first {
            job.blob(1, &need("cmr10.pfb"));
        }
        settings(&mut job, 8, [level, 1, 5], Settings::default());
        job.font(1, &font, &[0, 1]).type1(1, 1, None, Some("cmr10"), whole, b"\0\0");
        let mut marks = Marks::default();
        marks.text(0, 10 * PT, 1, &font, text);
        job.page(0, &marks, None).render(0, 0, 1);
        job
    };
    for whole in [false, true] {
        let steps: [(&[u8], u8); 6] = [(b"\x00", 0), (b"\xa1", 0), (b"\xa1", 9), (b"\x00", 9), (b"\x00\xa1", 9), (b"\x00", 1)];
        let mut chain = Job::new(8);
        for (index, (text, level)) in steps.into_iter().enumerate() {
            let next = job(text, level, whole, index == 0).messages;
            if index == 0 {
                chain.messages = next;
            } else {
                chain.messages.extend(next);
            }
        }
        let pdfs = chain.run();
        assert_eq!(pdfs.len(), steps.len());
        for (index, (pdf, (text, level))) in pdfs.into_iter().zip(steps).enumerate() {
            assert!(pdf.unwrap() == job(text, level, whole, true).pdf(), "{index} {whole}");
        }
    }
}
