// SPDX-License-Identifier: GPL-2.0-or-later
//! What compressed streams of pictures and included PDFs may unpack to.

use crate::ntpf16_tests::{error, fuzz};
use crate::ntpf_tests::{image_job, md5_hex, one_image, stream_object, Job, Marks, Settings, PT};
use crate::pdf::epdf_font::{replaced_font, MapFont};
use crate::pdf::reader::PdfFile;
use crate::server::{Server, Step};
use crate::wire;

fn zlib(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

/// A PNG of these chunks (their CRCs are not read).
pub(crate) fn png(size: (u32, u32), depth: u8, color: u8, interlace: u8, more: &[(&[u8; 4], &[u8])], idat: &[u8]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], body: &[u8]| {
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(body);
        out.extend([0; 4]);
    };
    let mut head = [size.0.to_be_bytes(), size.1.to_be_bytes()].concat();
    head.extend([depth, color, 0, 0, interlace]);
    chunk(b"IHDR", &head);
    for (kind, body) in more {
        chunk(kind, body);
    }
    chunk(b"IDAT", idat);
    chunk(b"IEND", b"");
    out
}

/// A PDF of these objects, the first its catalog, without an xref.
pub(crate) fn pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.5\n".to_vec();
    for (index, object) in objects.iter().enumerate() {
        out.extend(format!("{} 0 obj\n", index + 1).bytes());
        out.extend(object);
        out.extend(b"\nendobj\n");
    }
    out.extend(b"trailer << /Root 1 0 R >>\nstartxref\n0\n%%EOF\n");
    out
}

pub(crate) fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    [format!("<< {entries} /Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat()
}

/// A page whose contents are an array of `contents`, repeated.
pub(crate) fn page_file(contents: Vec<u8>, times: usize) -> Vec<u8> {
    let page = format!("<< /Type /Page /MediaBox [0 0 10 10] /Contents [{}] >>", "4 0 R ".repeat(times));
    pdf(&[b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(), page.into_bytes(), contents])
}

/// With \pdfimagehicolor.
pub(crate) fn hicolor(job: &mut Job) {
    let settings = &mut job.messages.iter_mut().find(|(kind, _)| *kind == wire::SETTINGS).unwrap().1;
    let at = settings.windows(15).position(|part| part == b"2026.12.17:1200").unwrap() + 15;
    settings[at] = 1;
}

/// Every kind of PNG that is not copied as it is: the bytes written are
/// those of 6c22bd5, which held a whole picture as 16-bit samples.
#[test]
fn pngs_are_unpacked_row_by_row() {
    let mut state = 1u32;
    let mut random = || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) as u8
    };
    let palette: Vec<u8> = (0..48).map(|_| random()).collect();
    let mut all = Vec::new();
    let mut count = 0;
    for (color, depths) in [(0u8, &[1u8, 2, 4, 8, 16][..]), (2, &[8, 16]), (3, &[1, 2, 4, 8]), (4, &[8, 16]), (6, &[8, 16])] {
        for &depth in depths {
            for interlace in [0, 1] {
                for (size, transparent, missing) in [((13, 11), true, 0), ((13, 11), false, 0), ((3, 2), true, 0), ((1, 9), false, 0), ((17, 8), true, 40), ((8, 8), false, 3)] {
                    if transparent && color >= 4 {
                        continue;
                    }
                    // Any bytes are pixels; the filter types go round.
                    let bits = usize::from(depth) * [1, 0, 3, 1, 2, 0, 4][usize::from(color)];
                    let passes: &[(u32, u32, u32, u32)] =
                        if interlace == 1 { &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)] } else { &[(0, 0, 1, 1)] };
                    let mut raw = Vec::new();
                    for &(x, y, dx, dy) in passes {
                        if x >= size.0 || y >= size.1 {
                            continue;
                        }
                        for row in 0..(size.1 - y).div_ceil(dy) {
                            raw.push((row % 5) as u8);
                            raw.extend((0..((size.0 - x).div_ceil(dx) as usize * bits).div_ceil(8)).map(|_| random()));
                        }
                    }
                    raw.truncate(raw.len().saturating_sub(missing));
                    if missing == 0 {
                        raw.extend([9; 5]);
                    }
                    let trns: &[u8] = if color == 0 { &[0, 1] } else { &[0, 200, 0, 7, 0, 9] };
                    let mut more: Vec<(&[u8; 4], &[u8])> = vec![(b"sRGB", b"\0"), (b"PLTE", &palette)];
                    if transparent {
                        more.push((b"tRNS", trns));
                    }
                    let file = png(size, depth, color, interlace, &more, &zlib(&raw));
                    for high in [false, true] {
                        let mut job = image_job(false, &file, "./a.png");
                        if high {
                            hicolor(&mut job);
                        }
                        job.record(&format!("png-{color}-{depth}-{interlace}-{}-{transparent}-{missing}-{high}", size.0));
                        all.extend(job.pdf());
                        count += 1;
                    }
                }
            }
        }
    }
    assert_eq!((count, md5_hex(&all).as_str()), (312, "2e9786c0c0f6ba27392ceb0fb1903e27"));
}

#[test]
fn a_png_that_lies_about_its_size_is_refused() {
    let data = zlib(&[0; 5000]);
    let message = |file: &[u8]| {
        let (code, message) = error(&image_job(false, file, "./a.png"));
        assert_eq!(code, 9, "{message}");
        message
    };
    // sRGB: not copied as it is.
    let srgb: &[(&[u8; 4], &[u8])] = &[(b"sRGB", b"\0")];
    for interlace in [0, 1] {
        assert!(message(&png((60_000, 60_000), 8, 2, interlace, srgb, &data)).contains("Not enough image data"));
        assert!(message(&png((1_000_000, 1_000_000), 16, 6, interlace, srgb, &data)).contains("Not enough image data"));
        assert!(message(&png((20_000, 20_000), 8, 2, interlace, srgb, &data)).contains("Not enough image data"));
    }
    let over = png((60_000, 60_000), 8, 2, 0, srgb, &vec![0; 11_000_000]);
    assert!(message(&over).ends_with("unpacks to too much data: ./a.png (image object 1)"));
    // One bit a pixel becomes 16 with a transparent color.
    assert!(message(&png((60_000, 60_000), 1, 0, 0, &[(b"tRNS", &[0, 1])], &data)).contains("Not enough image data"));
    for (size, depth, color, interlace) in [((0, 1), 8, 0, 0), ((1, 1_000_001), 8, 0, 0), ((1 << 31, 1), 8, 0, 0), ((1, 1), 0, 0, 0), ((1, 1), 255, 0, 0), ((1, 1), 4, 2, 0), ((1, 1), 8, 5, 0), ((1, 1), 8, 3, 0), ((1, 1), 8, 0, 2)] {
        assert_eq!(message(&png(size, depth, color, interlace, srgb, &data)), "libpng: internal error: ./a.png (image object 1)");
    }
    // A blank page is well below Flate's own ratio.
    let blank = png((4000, 4000), 8, 2, 0, srgb, &zlib(&vec![0; 12_001 * 4000]));
    assert!(blank.len() < 60_000);
    assert_eq!(stream_object(&one_image(false, &blank, "./a.png"), 1).1.len(), 48_000_000);
}

#[test]
fn an_included_page_unpacks_within_limits() {
    let contents = stream("/Filter [/FlateDecode /FlateDecode]", &zlib(&zlib(&vec![b' '; 3_000_000])));
    let good = one_image(false, &page_file(contents, 2), "./a.pdf");
    assert_eq!(stream_object(&good, 1).1.len(), 6_000_001);
    // Predictors with rows of any length.
    for columns in ["1000000000000", "9223372036854775807", "-1"] {
        let parms = format!("/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns {columns} /Colors 4 >>");
        let job = image_job(false, &page_file(stream(&parms, &zlib(&[2; 100])), 1), "./a.pdf");
        match job.run().pop().unwrap() {
            Ok(_) => assert_eq!(columns, "-1"),
            Err((code, fields)) => assert!(code == 9 && fields[0].contains("bad predictor"), "{fields:?}"),
        }
    }
    // An object stream over its limit, which holds the pages.
    let file = |padding: usize| {
        let mut objects = b"2 0 3 42 << /Type /Pages /Kids [3 0 R] /Count 1 >> ".to_vec();
        let first = 9;
        objects.extend(b"<< /Type /Page /MediaBox [0 0 10 10] /Contents 4 0 R >>");
        objects.resize(objects.len() + padding, b' ');
        let mut out = b"%PDF-1.5\n".to_vec();
        let mut offsets = [0u32; 7];
        for (number, body) in [
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (4, stream("", b"0 g")),
            (5, stream(&format!("/Type /ObjStm /N 2 /First {first} /Filter /FlateDecode"), &zlib(&objects))),
        ] {
            offsets[number] = out.len() as u32;
            out.extend([format!("{number} 0 obj\n").as_bytes(), &body, b"\nendobj\n"].concat());
        }
        let start = out.len() as u32;
        let mut table = vec![0u8; 6];
        for (kind, two, three) in [(1u8, offsets[1], 0u8), (2, 5, 0), (2, 5, 1), (1, offsets[4], 0), (1, offsets[5], 0), (1, start, 0)] {
            table.push(kind);
            table.extend(two.to_be_bytes());
            table.push(three);
        }
        out.extend([b"6 0 obj\n", &stream("/Type /XRef /Root 1 0 R /Size 7 /W [1 4 1]", &table)[..], b"\nendobj\n"].concat());
        out.extend(format!("startxref\n{start}\n%%EOF\n").bytes());
        out
    };
    one_image(false, &file(0), "./a.pdf");
    if std::env::var_os("NTPF_LARGE").is_some() {
        one_image(false, &file(200_000_000), "./a.pdf");
        let (code, message) = error(&image_job(false, &file(300_000_000), "./a.pdf"));
        assert!(code == 9 && message.contains("unpack to too much data"), "{message}");
    }
    for xetex in [false, true] {
        fuzz(&image_job(xetex, &file(0), "./a.pdf"), 1500);
    }
}

/// The largest real figures, and files just over the limits; they take
/// minutes and gigabytes: NTPF_LARGE=1 cargo test --release large.
#[test]
fn large_files() {
    if std::env::var_os("NTPF_LARGE").is_none() {
        return crate::ntpf_tests::skipped("large_files", "NTPF_LARGE is not set");
    }
    let timed = |what: &str, job: Job| {
        job.record(what);
        let start = std::time::Instant::now();
        let reply = job.run().pop().unwrap();
        println!("{what}: {:?} in {:?}", reply.as_ref().map(Vec::len), start.elapsed());
        reply
    };
    // A0 at 600 dpi in RGB, blank and with noise in every fourth byte.
    let (width, height) = (19_866usize, 28_087usize);
    let mut raw = vec![0u8; (width * 3 + 1) * height];
    let srgb: &[(&[u8; 4], &[u8])] = &[(b"sRGB", b"\0")];
    let blank = png((width as u32, height as u32), 8, 2, 0, srgb, &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 1));
    println!("blank A0: {} bytes", blank.len());
    assert!(timed("blank A0", image_job(false, &blank, "./a.png")).is_ok());
    let mut state = 1u32;
    for (index, byte) in raw.iter_mut().enumerate() {
        if index % 16 == 5 {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            *byte = (state >> 16) as u8 % 5;
        }
    }
    let scan = png((width as u32, height as u32), 8, 2, 0, srgb, &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 1));
    println!("A0 scan: {} bytes", scan.len());
    assert!(timed("A0 scan", image_job(false, &scan, "./a.png")).is_ok());
    drop(raw);
    // A page of a map of 1.9 GB, and one of 2.2 GB in a small file.
    let mut map = Vec::new();
    while map.len() < 1_900_000_000 {
        map.extend_from_slice(b"123.456 234.567 l\n");
    }
    let file = page_file(stream("/Filter /FlateDecode", &miniz_oxide::deflate::compress_to_vec_zlib(&map, 1)), 1);
    assert!(timed("map", image_job(false, &file, "./a.pdf")).is_ok());
    map.resize(2_200_000_000, b' ');
    let file = page_file(stream("/Filter [/FlateDecode /FlateDecode]", &zlib(&miniz_oxide::deflate::compress_to_vec_zlib(&map, 1))), 1);
    println!("bomb: {} bytes", file.len());
    let (code, fields) = timed("bomb", image_job(false, &file, "./a.pdf")).unwrap_err();
    assert!(code == 9 && fields[0].contains("unpacks to too much data: ./a.pdf (image object 1)"), "{fields:?}");
    // A predictor's row of 10^9 bytes.
    let parms = "/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 1000000000 >>";
    timed("columns", image_job(false, &page_file(stream(parms, &zlib(&[2; 100])), 1), "./a.pdf")).unwrap_err();
    // 5000 objects at the place of one stream of 1 MB: a PDF of 5 GB.
    let file = one_place(5000, &stream("", &vec![b' '; 1_000_000]));
    assert_eq!(timed("one place", image_job(false, &file, "./a.pdf")), Err((6, Vec::new())));
    // 200 objects at the place of one array, 10 GB of parsed values: the
    // work of reading them is over its limit before the memory is.
    let (code, fields) = timed("arrays", image_job(false, &one_place(200, &array(1_000_000)), "./a.pdf")).unwrap_err();
    assert!(code == 9 && fields[0].contains("the file's streams unpack to too much data"), "{fields:?}");
    // The same ends with ERROR 6 at a ceiling.
    let job = image_job(false, &one_place(200, &array(1_000_000)), "./a.pdf");
    assert_eq!(job.run_on(Server::with_max_pdf(Some(50_000_000))).pop().unwrap(), Err((6, Vec::new())));
    // 1 MiB of blanks, 3000 times.
    let file = page_file(stream("/Filter /FlateDecode", &zlib(&vec![b' '; 1 << 20])), 3000);
    let (code, fields) = timed("repeated", image_job(false, &file, "./a.pdf")).unwrap_err();
    assert!(code == 9 && fields[0].contains("the page's contents unpack"), "{fields:?}");
}

/// The recorded XeTeX-mode streams, and those NTPF_FUZZ names (one file a
/// line; NTPF_ROUNDS each).
#[test]
fn malformed_recorded_jobs_are_errors() {
    for name in ["e1-images-15.ntpf", "e1-images-14.ntpf", "e1-links-15.ntpf", "e1-action0-15.ntpf"] {
        fuzz(&crate::ntpf_tests::fixture15(name), 1000);
    }
    let Some(list) = std::env::var_os("NTPF_FUZZ") else { return };
    let rounds = std::env::var("NTPF_ROUNDS").map_or(300, |rounds| rounds.parse().unwrap());
    for path in std::fs::read_to_string(list).unwrap().lines() {
        println!("{path}");
        let mut input = &std::fs::read(path).unwrap()[..];
        let mut messages = Vec::new();
        while let Some(message) = wire::read_message(&mut input).unwrap() {
            messages.push(message);
        }
        fuzz(&Job { messages }, rounds);
    }
}

/// `--max-pdf-bytes`: ERROR 6, in a DONE message or a file, and the next
/// job is served.
#[test]
fn the_caller_can_lower_the_ceiling() {
    let srgb: &[(&[u8; 4], &[u8])] = &[(b"sRGB", b"\0")];
    let rows = vec![0; 3001 * 1000];
    let png = png((1000, 1000), 8, 2, 0, srgb, &zlib(&rows));
    let page = page_file(stream("/Filter /FlateDecode", &zlib(&vec![b' '; 1_000_000])), 3);
    let small = page_file(stream("", b"0 g"), 1);
    for (xetex, name, data) in [(false, "./a.png", &png), (true, "./a.png", &png), (false, "./a.pdf", &page), (true, "./a.pdf", &page)] {
        let job = image_job(xetex, data, name);
        let whole = job.run().pop().unwrap().unwrap().len() as u64;
        let run = |max: u64| job.run_on(Server::with_max_pdf(Some(max))).pop().unwrap();
        // XeTeX mode compresses the picture, but unpacks it first.
        let needs = if xetex && name == "./a.png" { 3_100_000 } else { whole };
        assert_eq!(run(needs).unwrap().len() as u64, whole);
        assert_eq!(run(2_900_000), Err((6, Vec::new())), "{name}");
        assert_eq!(run(1000), Err((6, Vec::new())), "{name}");
    }
    let file = std::env::temp_dir().join(format!("novatex-pdf-ceiling-{}.pdf", std::process::id()));
    let mut server = Server::with_max_pdf(Some(2_900_000));
    for (data, done) in [(&page, false), (&small, true)] {
        let job = image_job(false, data, "./a.pdf");
        for (kind, payload) in &job.messages {
            let payload = if *kind == wire::RENDER {
                // mode, range, a file, range glyphs.
                let mut w = wire::Writer::default();
                w.u8(0).u32(0).u32(1).u8(1).bytes(file.to_str().unwrap().as_bytes()).u8(0);
                w.out
            } else {
                payload.clone()
            };
            if let Step::Reply(kind, payload) = server.handle(*kind, payload) {
                if kind != wire::HELLO_REPLY {
                    assert_eq!((kind, payload[0]), if done { (wire::DONE, 1) } else { (wire::ERROR, 6) });
                }
            }
        }
        assert_eq!(file.exists(), done);
    }
    std::fs::remove_file(file).unwrap();
}

/// Image object 1 of a XeTeX or pdfTeX job is the page of `file` that the
/// destination `name` is on.
fn named_page_job(file: &[u8], name: &str) -> Job {
    let mut job = image_job(false, file, "./a.pdf");
    let object = &mut job.messages.iter_mut().find(|(kind, _)| *kind == wire::OBJECT).unwrap().1;
    // After the name, the blob and the page: no named destination.
    let at = object.windows(7).position(|part| part == b"./a.pdf").unwrap() + 15;
    assert_eq!(object[at], 0);
    let mut dest = vec![1];
    dest.extend((name.len() as u32).to_le_bytes());
    dest.extend(name.bytes());
    object.splice(at..=at, dest);
    job
}

/// A name tree is looked through up to a number of nodes and names.
#[test]
fn a_named_destination_is_found_or_given_up() {
    let file = |tree: &str, leaf: &str| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R /Names << /Dests 5 0 R >> >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /MediaBox [0 0 10 10] /Contents 4 0 R >>".to_vec(),
            stream("", b"0 g"),
            tree.as_bytes().to_vec(),
            leaf.as_bytes().to_vec(),
        ])
    };
    let leaf = "<< /Names [(a) [3 0 R /Fit] (b) [3 0 R /Fit]] >>";
    // A node that names itself does no harm to what comes before it.
    for tree in ["<< /Kids [6 0 R] >>", "<< /Kids [6 0 R 5 0 R 5 0 R] >>"] {
        named_page_job(&file(tree, leaf), "b").pdf();
    }
    assert!(named_page_job(&file("<< /Kids [6 0 R] >>", leaf), "c").run().pop().unwrap().unwrap_err().1[0].contains("invalid destination"));
    let many = format!("<< /Names [{}] >>", "(a) 0 ".repeat(100_000));
    let kids = format!("<< /Kids [{}] >>", "6 0 R ".repeat(200_000));
    for (tree, leaf) in [("<< /Kids [5 0 R 5 0 R] >>", leaf), (&kids, &many)] {
        let start = std::time::Instant::now();
        let (code, fields) = named_page_job(&file(tree, leaf), "c").run().pop().unwrap().unwrap_err();
        assert!(code == 9 && fields[0].contains("name tree too large"), "{fields:?}");
        assert!(start.elapsed().as_secs() < 60);
    }
}

#[test]
fn a_protected_pdf_is_an_error() {
    let plain = String::from_utf8(page_file(stream("", b"0 g"), 1)).unwrap();
    let with = |entry: &str| plain.replace("trailer << ", &format!("trailer << {entry} ")).into_bytes();
    assert_ne!(with("/A 1"), plain.as_bytes());
    // The same without a trailer, and with a cross-reference stream.
    let xref = "9 0 obj\n<< /Type /XRef /Encrypt << /Filter /Standard >> /Length 0 >>\nstream\n\nendstream\nendobj\n";
    let broken = |plain: &str| format!("{}{xref}startxref\n0\n%%EOF\n", &plain[..plain.find("trailer").unwrap()]).into_bytes();
    let hidden = broken(&plain.replace("/Type /Catalog", "/Type /Cat"));
    for xetex in [false, true] {
        for file in [with("/Encrypt << /Filter /Standard /V 1 >>"), with("/Encrypt 4 0 R"), with("/Encrypt 1"), broken(&plain), hidden.clone()] {
            let (code, fields) = image_job(xetex, &file, "./a.pdf").run().pop().unwrap().unwrap_err();
            assert!(code == 9 && fields[0].contains("this PDF is protected"), "{fields:?}");
        }
        // Cut off before the trailer: only the dictionary itself is left.
        let cut = format!("{}9 0 obj\n<< /Filter /Standard /V 1 /O (o) /U (u) >>\nendobj\n", &plain[..plain.find("trailer").unwrap()]);
        let (code, fields) = image_job(xetex, cut.as_bytes(), "./a.pdf").run().pop().unwrap().unwrap_err();
        assert!(code == 9 && fields[0].contains("this PDF is protected"), "{fields:?}");
        image_job(xetex, &with("/Encrypt null"), "./a.pdf").pdf();
    }
}

/// An array of `count` numbers.
fn array(count: usize) -> Vec<u8> {
    format!("[{}]", "1 ".repeat(count)).into_bytes()
}

/// A page whose resources name `count` objects, all at the place of one.
fn one_place(count: usize, body: &[u8]) -> Vec<u8> {
    let mut file = b"%PDF-1.4\n".to_vec();
    let last = count + 5;
    let names: String = (5..last).map(|number| format!("/X{number} {number} 0 R ")).collect();
    let page = format!("<< /Type /Page /MediaBox [0 0 10 10] /Contents 4 0 R /Resources << /XObject << {names} >> >> >>");
    let mut offsets = Vec::new();
    for body in [b"<< /Type /Catalog /Pages 2 0 R >>", &b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"[..], page.as_bytes(), &stream("", b"0 g"), body] {
        offsets.push(file.len());
        file.extend([format!("{} 0 obj\n", offsets.len()).as_bytes(), body, b"\nendobj\n"].concat());
    }
    let xref = file.len();
    file.extend(format!("xref\n0 {last}\n0000000000 65535 f \n").bytes());
    for number in 1..last {
        file.extend(format!("{:010} 00000 n \n", offsets[number.min(5) - 1]).bytes());
    }
    file.extend(format!("trailer\n<< /Root 1 0 R /Size {last} >>\nstartxref\n{xref}\n%%EOF\n").bytes());
    file
}

/// What is parsed of included files is bounded by the caller's ceiling too,
/// all files of a job together.
#[test]
fn parsed_objects_count_for_the_ceiling() {
    // About 6 MB of values for each number, in a PDF of 0.2 MB each.
    let file = |count| one_place(count, &array(100_000));
    let run = |job: &Job, max: u64| job.run_on(Server::with_max_pdf(Some(max))).pop().unwrap();
    let small = image_job(false, &file(4), "./a.pdf");
    let whole = small.pdf();
    assert!(run(&small, 1_000_000) == Ok(whole));
    let large = image_job(false, &file(20), "./a.pdf");
    assert!(large.pdf().len() < 6_000_000);
    assert_eq!(run(&large, 20_000_000), Err((6, Vec::new())));
    assert!(run(&large, 200_000_000).is_ok());
    // Strings count as well.
    let strings = image_job(false, &one_place(100, format!("({})", "a".repeat(1_000_000)).as_bytes()), "./a.pdf");
    assert_eq!(run(&strings, 60_000_000), Err((6, Vec::new())));
}

/// tests/fixtures/encrypted: one page, plain and encrypted in each way,
/// written with pypdf's ciphers; then gs-*, quartz and dpx-* files that
/// Ghostscript, macOS and xdvipdfmx encrypted. The user password is empty,
/// but for password*. The derivation of r6-stop-* ends at the first round
/// that may end it.
fn encrypted(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/encrypted/{name}.pdf", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

const SAME_PAGE: [&str; 9] = ["rc4-40", "rc4-128", "aes-128", "aes-256-r5", "aes-256", "aes-128-metadata", "aes-256-metadata", "r6-stop-1", "r6-stop-2"];
/// identity: the page's contents have a /Crypt filter of their own.
const OTHER_FILES: [&str; 7] = ["identity", "gs-r2", "gs-r3", "quartz", "dpx-40", "dpx-128", "dpx-256"];

/// A file the empty password opens gives the bytes of the same file without
/// encryption.
#[test]
fn encrypted_pdfs_that_need_no_password() {
    for xetex in [false, true] {
        let plain = one_image(xetex, &encrypted("plain"), "./a.pdf");
        for name in SAME_PAGE {
            assert!(one_image(xetex, &encrypted(name), "./a.pdf") == plain, "{name}");
        }
        for name in OTHER_FILES {
            let file = one_image(xetex, &encrypted(name), "./a.pdf");
            assert!(crate::ntpf17_tests::objects(&file).values().any(|(_, data)| data.contains("1 0 0 rg") && data.contains(" re")), "{name}");
            assert!(crate::ntpf17_tests::objects(&file).values().all(|(text, _)| !text.contains("/Crypt")), "{name}");
        }
        // Updated by a tool that forgot /Encrypt and /ID, with a table that
        // can be read and one that cannot.
        for readable in [true, false] {
            let update = |name: &str| {
                let mut file = encrypted(name);
                let at = file.windows(10).rposition(|part| part == b"startxref\n").unwrap() + 10;
                let old = std::str::from_utf8(&file[at..]).unwrap().lines().next().unwrap().to_owned();
                let start = if readable { file.len() } else { 0 };
                file.extend(format!("xref\n0 1\n0000000000 65535 f \ntrailer << /Root 1 0 R /Prev {old} >>\nstartxref\n{start}\n%%EOF\n").bytes());
                file
            };
            for name in ["aes-128", "rc4-128"] {
                assert!(one_image(xetex, &update(name), "./a.pdf") == one_image(xetex, &update("plain"), "./a.pdf"), "{name}");
            }
            let (code, message) = error(&image_job(xetex, &update("password"), "./a.pdf"));
            assert!(code == 9 && message.contains("this PDF is protected"), "{message}");
        }
        // Without its cross-reference table.
        let cut = |name: &str| {
            let file = encrypted(name);
            let at = file.windows(9).rposition(|part| part == b"startxref").unwrap();
            [&file[..at], b"startxref\n0\n%%EOF\n"].concat()
        };
        assert!(one_image(xetex, &cut("aes-128"), "./a.pdf") == one_image(xetex, &cut("plain"), "./a.pdf"));
    }
}

#[test]
fn encrypted_pdfs_that_are_refused() {
    // The first digit after `from`, another one.
    let digit = |name: &str, from: &[u8]| {
        let mut file = encrypted(name);
        let at = file.windows(from.len()).position(|part| part == from).unwrap_or_else(|| panic!("{name}")) + from.len();
        file[at] = if file[at] == b'0' { b'1' } else { b'0' };
        file
    };
    let replaced = |name: &str, from: &[u8], to: &[u8]| {
        let mut file = encrypted(name);
        let at = file.windows(from.len()).position(|part| part == from).unwrap_or_else(|| panic!("{name}"));
        file.splice(at..at + from.len(), to.iter().copied());
        file
    };
    for xetex in [false, true] {
        for (file, text) in [
            (encrypted("password"), "this PDF is protected"),
            (encrypted("password-rc4"), "this PDF is protected"),
            (encrypted("no-printing"), "this PDF does not allow printing"),
            (digit("aes-256", b"/UE <"), "this PDF is protected"),
            (digit("aes-256-r5", b"/UE <"), "this PDF is protected"),
            (digit("aes-256", b"/Perms <"), "this PDF is protected"),
            // No such object.
            (replaced("aes-128", b"/Encrypt 8 0 R", b"/Encrypt 7 0 R"), "this PDF is protected"),
            (replaced("aes-128", b"/Encrypt 8 0 R", b"/Encrypt 9 0 R"), "this PDF is protected"),
            // Another handler, version, key and method.
            (replaced("aes-128", b"/Standard", b"/Standarx"), "this PDF is protected"),
            (replaced("aes-128", b"/V 4", b"/V 3"), "this PDF is protected"),
            (replaced("aes-128", b"/AESV2", b"/AESV9"), "this PDF is protected"),
            (replaced("aes-128", b"/ID [<30", b"/ID [<31"), "this PDF is protected"),
            (replaced("aes-128-metadata", b"/EncryptMetadata false", b"/EncryptMetadata true "), "this PDF is protected"),
            (replaced("identity", b"/Name /Identity", b"/Name /Identitx"), "this PDF is protected"),
        ] {
            let (code, message) = error(&image_job(xetex, &file, "./a.pdf"));
            assert!(code == 9 && message.contains(text), "{message}");
        }
    }
}

/// The file with its last section replaced by one with these objects too:
/// the first number, how many numbers name the place, and the body. `more`:
/// further entries of the trailer.
fn updated(name: &str, objects: &[(u32, usize, Vec<u8>)], more: &str) -> Vec<u8> {
    let mut file = encrypted(name);
    let at = file.windows(10).rposition(|part| part == b"startxref\n").unwrap() + 10;
    let old = std::str::from_utf8(&file[at..]).unwrap().lines().next().unwrap().to_owned();
    let mut table = String::new();
    for (number, count, body) in objects {
        table += &format!("{number} {count}\n{}", format!("{:010} 00000 n \n", file.len()).repeat(*count));
        file.extend([format!("{number} 0 obj\n").as_bytes(), body, b"\nendobj\n"].concat());
    }
    let start = file.len();
    file.extend(format!("xref\n{table}trailer << /Root 1 0 R /Size 100000 /Prev {old} {more} >>\nstartxref\n{start}\n%%EOF\n").bytes());
    file
}

fn refused(xetex: bool, file: &[u8], text: &str) {
    let start = std::time::Instant::now();
    let (code, message) = error(&image_job(xetex, file, "./a.pdf"));
    assert!(code == 9 && message.contains(text), "{code} {message}");
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// Page 3 of the encrypted files, with these resources and contents.
fn page_with(resources: &str, contents: &str) -> (u32, usize, Vec<u8>) {
    (3, 1, format!("<< /Type /Page /Parent 2 0 R /Contents {contents} /Resources << {resources} >> >>").into_bytes())
}

/// Objects that name one long stream again and again: the strings and
/// streams a file has decrypted are counted, wherever they are read.
#[test]
fn encrypted_data_read_again_and_again() {
    const TOO_MUCH: &str = "encrypted data takes too long to read";
    let long = |entries: &str| stream(entries, &vec![0; 1 << 18]);
    let names = |count: usize, from: usize| (0..count).map(|index| format!("/X{index} {} 0 R ", from + index)).collect::<String>();
    // The contents of a page, an array of one stream's numbers.
    let contents = page_with("", &format!("[{}]", (0..100).map(|index| format!("{} 0 R ", 1000 + index)).collect::<String>()));
    refused(false, &updated("aes-128", &[contents, (1000, 100, long(""))], ""), TOO_MUCH);
    // Streams that are copied.
    let copied = page_with(&format!("/XObject << {} >>", names(100, 1000)), "4 0 R");
    refused(false, &updated("aes-128", &[copied, (1000, 100, long("/Type /XObject"))], ""), TOO_MUCH);
    // Strings.
    let strings = page_with(&format!("/Properties << {} >>", names(100, 1000)), "4 0 R");
    refused(false, &updated("aes-128", &[strings, (1000, 100, format!("<< /A ({}) >>", "a".repeat(1 << 18)).into_bytes())], ""), TOO_MUCH);
    // Font programs: many fonts with one, which is read once, and many
    // numbers for the place of one.
    let fonts = |programs: usize| {
        let mut all = vec![page_with(&format!("/Font << {} >>", names(100, 1000)), "4 0 R"), (5000, programs, long(""))];
        for index in 0..100u32 {
            all.push((1000 + index, 1, format!("<< /Type /Font /Subtype /Type1 /BaseFont /CMR10 /FontDescriptor {} 0 R >>", 2000 + index).into_bytes()));
            all.push((2000 + index, 1, format!("<< /Type /FontDescriptor /FontName /CMR10 /FontFile {} 0 R >>", 5000 + index as usize % programs).into_bytes()));
        }
        all
    };
    let read = |programs: usize| {
        let file = PdfFile::parse(updated("aes-128", &fonts(programs), "").into()).unwrap();
        let mapped = std::sync::Arc::new(MapFont { ps_name: b"CMR10".to_vec(), program: b"".as_slice().into(), flags: None, subset: true });
        for number in 1000..1100 {
            let font = replaced_font(&file, number, &|_| Some(mapped.clone()));
            // Nothing more is read of a file beyond a limit.
            assert!(font.is_some() || file.within_limits().is_err());
        }
        file.within_limits()
    };
    assert_eq!(read(1), Ok(()));
    assert!(read(100).unwrap_err().0.contains(TOO_MUCH));
}

/// Forty pages of an encrypted file on forty pages of a job, which share
/// their long contents: they are copied for each and decrypted once.
#[test]
fn pages_of_an_encrypted_file_that_share_a_stream() {
    let long: String = (0..30_000).map(|line| format!("{line} 0 m\n")).collect();
    let file = |name: &str, own: bool| {
        let kids: String = (0..40).map(|page| format!("{} 0 R ", 100 + page)).collect();
        // The stream is not encrypted: what comes out is no drawing, but
        // as long.
        let mut objects = vec![(2, 1, format!("<< /Type /Pages /Kids [{kids}] /Count 40 /MediaBox [0 0 100 70] >>").into_bytes())];
        for page in 0..40 {
            let shared = if own { 1000 + page } else { 1000 };
            objects.push((100 + page, 1, format!("<< /Type /Page /Parent 2 0 R /Contents {shared} 0 R >>").into_bytes()));
        }
        objects.push((1000, 40, stream("", long.as_bytes())));
        updated(name, &objects, "")
    };
    let job = |file: &[u8]| {
        let mut job = Job::new(4);
        job.blob(4, file);
        job.settings(Settings::default());
        for page in 0..40u32 {
            crate::ntpf_tests::image14(&mut job, page + 1, 4, "./a.pdf", &[], 0, 0);
            let object = &mut job.messages.last_mut().unwrap().1;
            let at = object.windows(7).position(|part| part == b"./a.pdf").unwrap() + 11;
            object[at..at + 4].copy_from_slice(&(page + 1).to_le_bytes());
            let mut marks = Marks::default();
            marks.image(0, 100 * PT, page as i32 + 1, 6_578_176, 6_578_176);
            job.page(page, &marks, None);
        }
        job.render(0, 0, 40);
        job
    };
    for name in ["plain", "aes-128", "aes-256", "rc4-128"] {
        let pdf = job(&file(name, false)).pdf();
        assert!(pdf.len() > 40 * (long.len() - 100), "{name}: {}", pdf.len());
    }
    // An array of contents is unpacked for each page: with more of them
    // than the total allows, the error names the file and the picture.
    crate::pdf::reader::TEST_WORK.with(|work| work.set(1 << 20));
    let mut arrays = file("plain", false);
    let (one, array) = (b"/Type /Page /Parent 2 0 R /Contents 1000 0 R", b"/Type /Page/Parent 2 0 R /Contents[1000 0 R]");
    for at in 0..arrays.len() - one.len() {
        if arrays[at..].starts_with(one) {
            // The offsets stay.
            arrays[at..at + one.len()].copy_from_slice(array);
        }
    }
    let (code, message) = error(&job(&arrays));
    let place = message.strip_prefix("PDF inclusion: the file's streams unpack to too much data: ./a.pdf (image object ").and_then(|rest| rest.strip_suffix(')'));
    assert!(code == 9 && place.is_some_and(|object| (2..=40).contains(&object.parse().unwrap())), "{code} {message}");
    crate::pdf::reader::TEST_WORK.with(|work| work.set(1 << 32));
    // Different numbers for the one place count each time.
    let (code, message) = error(&job(&file("aes-128", true)));
    assert!(code == 9 && message.contains("encrypted data takes too long to read"), "{code} {message}");
}

/// Filters are counted before they are looked at.
#[test]
fn long_lists_of_filters() {
    let names: String = (0..1000).map(|index| format!("/X{index} {} 0 R ", 1000 + index)).collect();
    let file = |filters: usize| {
        let list = format!("[{}]", "/A ".repeat(filters)).into_bytes();
        updated("aes-128", &[page_with(&format!("/XObject << {names} >>"), "4 0 R"), (20, 1, list), (1000, 1000, stream("/Filter 20 0 R", b"0 g"))], "")
    };
    image_job(false, &file(16), "./a.pdf").pdf();
    for count in [17, 700_000] {
        refused(false, &file(count), "too many filters");
    }
}

/// A /Crypt filter that is not the first one.
#[test]
fn crypt_filters_in_other_places() {
    let from = b"[/Crypt /FlateDecode] /DecodeParms [<< /Type /CryptFilterDecodeParms /Name /Identity >> null]";
    let moved = |to: &str| {
        let file = encrypted("identity");
        let at = file.windows(from.len()).position(|part| part == from).unwrap();
        // The offsets stay.
        [&file[..at], format!("{to:<width$}", width = from.len()).as_bytes(), &file[at + from.len()..]].concat()
    };
    for xetex in [false, true] {
        let default = one_image(xetex, &moved("[/FlateDecode /Crypt] /DecodeParms [null << /Name /StdCF >>]"), "./a.pdf");
        assert!(crate::ntpf17_tests::objects(&default).values().all(|(text, _)| !text.contains("Crypt")));
        for other in [
            "[/FlateDecode /Crypt] /DecodeParms [null << /Name /Identity >>]",
            "[/FlateDecode /Crypt]",
            "[/Crypt /Crypt] /DecodeParms [<< /Name /StdCF >> << /Name /StdCF >>]",
        ] {
            refused(xetex, &moved(other), "this PDF is protected");
        }
    }
}

/// Whether a file is encrypted is decided from all of it.
#[test]
fn encryption_that_no_trailer_in_use_names() {
    const PROTECTED: &str = "this PDF is protected";
    let cut = |name: &str, word: &[u8]| {
        let file = encrypted(name);
        let at = file.windows(word.len()).rposition(|part| part == word).unwrap();
        file[..at].to_vec()
    };
    let later = b"trailer << /Root 1 0 R /Size 9 >>\nstartxref\n0\n%%EOF\n";
    // A cross-reference stream, and then a classic trailer.
    let hybrid = |entry: &str| {
        let stream = stream(&format!("/Type /XRef /Size 9 /W [1 1 1] /Root 1 0 R {entry}"), b"");
        [&cut("aes-128", b"xref\n0 ")[..], b"30 0 obj\n", &stream, b"\nendobj\n", later].concat()
    };
    // More trailers than are looked at.
    let many = |name: &str| [&encrypted(name)[..], &b"trailer << /Root 1 0 R >>\n".repeat(100), b"startxref\n0\n%%EOF\n"].concat();
    // A sound table that starts anew, with or without the dictionary.
    let anew = |name: &str| {
        let file = encrypted(name);
        let table = cut(name, b"trailer")[cut(name, b"xref\n0 ").len()..].to_vec();
        [&file[..], &table, format!("trailer << /Root 1 0 R /Size 9 >>\nstartxref\n{}\n%%EOF\n", file.len()).as_bytes()].concat()
    };
    for xetex in [false, true] {
        refused(xetex, &hybrid("/Encrypt 8 0 R"), PROTECTED);
        // Only the dictionary itself.
        refused(xetex, &hybrid(""), PROTECTED);
        refused(xetex, &many("aes-128"), PROTECTED);
        refused(xetex, &anew("aes-128"), PROTECTED);
        let plain = one_image(xetex, &encrypted("plain"), "./a.pdf");
        for file in [many("plain"), anew("plain")] {
            assert!(one_image(xetex, &file, "./a.pdf") == plain);
        }
        // Another PDF, attached as it is.
        let attached = updated("plain", &[(40, 1, stream("/Type /EmbeddedFile", &encrypted("aes-256")))], "");
        assert!(one_image(xetex, &attached, "./a.pdf") == plain);
    }
}

/// The pages of the files as pdfTeX includes them.
#[test]
#[ignore = "needs TeX Live"]
fn encrypted_pdfs_as_pdftex() {
    let dir = crate::ntpf16_tests::work_dir("encrypted");
    for name in SAME_PAGE.iter().chain(&OTHER_FILES).chain(&["plain"]) {
        std::fs::write(dir.join("a.pdf"), encrypted(name)).unwrap();
        std::fs::write(dir.join("t.tex"), "\\pdfoutput=1 \\pdfhorigin=72bp \\pdfvorigin=71.626bp \\pdfpagewidth=590.648bp \\pdfpageheight=839.24bp \\pdfximage width 100bp height 100bp{a.pdf}\\setbox0\\hbox{\\pdfrefximage\\pdflastximage}\\shipout\\box0 \\end").unwrap();
        crate::ntpf16_tests::run(&dir, "pdftex", &["-interaction=batchmode", "t.tex"]);
        let want = crate::ntpf16_tests::drawn(&dir, "want", &std::fs::read(dir.join("t.pdf")).unwrap());
        assert!(want.0.iter().any(|&byte| byte < 200), "{name}: nothing drawn");
        let job = image_job(false, &encrypted(name), "./a.pdf");
        job.record(&format!("encrypted-{name}"));
        std::fs::write(dir.join("got.pdf"), job.pdf()).unwrap();
        let got = crate::ntpf16_tests::drawn(&dir, "got", &job.pdf());
        assert!(got.0 == want.0, "{name}: the pages differ at 600 dpi");
    }
}

#[test]
fn malformed_encrypted_pdfs_are_errors() {
    for name in ["rc4-40", "aes-128", "aes-256", "identity", "gs-r3", "dpx-256"] {
        fuzz(&image_job(false, &encrypted(name), "./a.pdf"), 30);
    }
}

/// A page with `count` Type 1 fonts, whose programs are `numbers` objects
/// at the place of one stream; `encoding` goes to their dictionaries and
/// `descriptor` to their descriptors.
pub(crate) fn fonts_at_one_place(count: usize, numbers: usize, program: &[u8], encoding: &str, descriptor: &str) -> Vec<u8> {
    let names: String = (0..count).map(|index| format!("/F{index} {} 0 R ", 1000 + index)).collect();
    let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Font << {names} >> >> >>");
    let mut objects = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, page.into_bytes()),
        (4, stream("", b"0 g")),
        (5, format!("({})", "/a".repeat(100_000)).into_bytes()),
        (6, format!("[{}]", "/a ".repeat(100_000)).into_bytes()),
    ];
    for index in 0..count {
        objects.push((1000 + index, format!("<< /Type /Font /Subtype /Type1 /BaseFont /CMR10 {encoding} /FontDescriptor {} 0 R >>", 3000 + index).into_bytes()));
        let own = 5000 + index % numbers;
        objects.push((3000 + index, format!("<< /Type /FontDescriptor /FontName /CMR10 {descriptor} /FontFile {own} 0 R >>").into_bytes()));
    }
    let mut file = b"%PDF-1.4\n".to_vec();
    let mut table = "xref\n".to_owned();
    for (number, body) in objects {
        table += &format!("{number} 1\n{:010} 00000 n \n", file.len());
        file.extend([format!("{number} 0 obj\n").as_bytes(), &body, b"\nendobj\n"].concat());
    }
    table += &format!("5000 {numbers}\n{}", format!("{:010} 00000 n \n", file.len()).repeat(numbers));
    file.extend([b"5000 0 obj\n", program, b"\nendobj\n"].concat());
    let start = file.len();
    file.extend(format!("{table}trailer << /Root 1 0 R /Size 9000 >>\nstartxref\n{start}\n%%EOF\n").bytes());
    file
}

/// Font programs that are long when unpacked, or unpacked again and again,
/// and names in dictionaries that many fonts share.
#[test]
fn fonts_that_unpack_to_too_much() {
    let packed = |unit: &[u8], size: usize| {
        let mut data = unit.repeat(size / unit.len());
        data.resize(size, b' ');
        stream("/Filter /FlateDecode", &miniz_oxide::deflate::compress_to_vec_zlib(&data, 6))
    };
    let refused = |file: &[u8], text: &str| {
        let start = std::time::Instant::now();
        let (code, message) = error(&crate::ntpf_tests::mapped_image_job(file, b""));
        assert!(code == 9 && message.contains(text), "{code} {message}");
        assert!(start.elapsed().as_secs() < 120, "{:?}", start.elapsed());
    };
    let long = packed(b"a ", (1 << 28) - 64);
    for count in [1, 20, 300] {
        refused(&fonts_at_one_place(count, count, &long, "", ""), "a compressed stream unpacks to too much data");
    }
    drop(long);
    // 4 GiB are nearly used up; a font of 1 MB counts for 8.
    let within = fonts_at_one_place(300, 300, &packed(b"a ", 1_000_000), "", "");
    let file = PdfFile::parse(within.into()).unwrap();
    file.work.take((1 << 32) - 100_000_000).unwrap();
    let mapped = std::sync::Arc::new(MapFont { ps_name: b"CMR10".to_vec(), program: b"".as_slice().into(), flags: None, subset: true });
    let read = (1000..1300).take_while(|&number| {
        replaced_font(&file, number, &|_| Some(mapped.clone()));
        file.within_limits().is_ok()
    });
    assert!((10..20).contains(&read.count()));
    assert!(file.within_limits().unwrap_err().0.contains("the file's streams unpack to too much data"));
    let short = stream("", b"dup 65 /alpha put eexec");
    refused(&fonts_at_one_place(300, 1, &short, "", "/CharSet 5 0 R"), "the file's streams unpack to too much data");
    refused(&fonts_at_one_place(300, 1, &short, "/Encoding << /Differences 6 0 R >>", ""), "the file's streams unpack to too much data");
}

/// The names of a program's encoding, in the file once or for each font.
#[test]
fn encodings_of_included_programs() {
    let program = b"%!PS-AdobeFont-1.0\n/Encoding 256 array dup 65 /alpha put\ndup 66/no put dup 300 /no put dup dup 67\n/gamma put readonly def currentfile eexec dup 68 /no put";
    let mapped = std::sync::Arc::new(MapFont { ps_name: b"CMR10".to_vec(), program: b"".as_slice().into(), flags: None, subset: true });
    for numbers in [1, 300] {
        let file = fonts_at_one_place(300, numbers, &stream("", program), "", "/CharSet (/alpha/gamma)");
        let file = PdfFile::parse(file.into()).unwrap();
        for number in 1000..1300 {
            let font = replaced_font(&file, number, &|_| Some(mapped.clone())).unwrap();
            let names = font.encoding.unwrap();
            let used: Vec<_> = names.iter().enumerate().filter_map(|(code, name)| Some((code, name.as_deref()?))).collect();
            assert_eq!(used, [(65, &b"alpha"[..]), (67, b"gamma")]);
            assert_eq!(font.charset.unwrap(), [b"alpha", b"gamma"]);
        }
        file.within_limits().unwrap();
    }
}

/// The longest Type 1 font of TeX Live, a hundred times.
#[test]
#[ignore = "needs TeX Live"]
fn a_long_font_program() {
    let pfb = crate::ntpf_tests::need("GaramondLibre-BoldItalic.pfb");
    let file = fonts_at_one_place(100, 100, &stream("/Filter /FlateDecode", &zlib(&pfb)), "", "");
    crate::ntpf_tests::mapped_image_job(&file, &crate::ntpf_tests::need("cmr10.pfb")).pdf();
}

/// A file of these objects: the first number, how many numbers name the
/// place, and the body. `packed` numbers from 20000 on are the first object
/// of a stream each, numbered from 10000 on; `trailer`: more entries.
fn numbered(objects: &[(usize, usize, Vec<u8>)], packed: usize, trailer: &str) -> Vec<u8> {
    let mut file = b"%PDF-1.5\n".to_vec();
    let (mut index, mut rows) = (String::new(), Vec::new());
    for (number, count, body) in objects {
        index += &format!("{number} {count} ");
        let row = [&[1u8][..], &(file.len() as u32).to_be_bytes(), &[0]].concat();
        rows.extend(row.repeat(*count));
        file.extend([format!("{number} 0 obj\n").as_bytes(), body, b"\nendobj\n"].concat());
    }
    index += &format!("20000 {packed}");
    for number in 0..packed {
        rows.extend([&[2u8][..], &(10_000 + number as u32).to_be_bytes(), &[0]].concat());
    }
    let start = file.len();
    file.extend([b"9 0 obj\n", &stream(&format!("/Type /XRef /Root 1 0 R /Size 99999 /W [1 4 1] /Index [{index}] {trailer}"), &rows)[..], b"\nendobj\n"].concat());
    file.extend(format!("startxref\n{start}\n%%EOF\n").bytes());
    file
}

/// A page tree of one page with these entries, and more objects.
fn one_page(entries: &str, more: Vec<(usize, usize, Vec<u8>)>) -> Vec<(usize, usize, Vec<u8>)> {
    let mut objects = vec![
        (1, 1, b"<< /Type /Catalog /Pages 2 0 R /Names << /Dests 8 0 R >> >>".to_vec()),
        (2, 1, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, 1, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] {entries} >>").into_bytes()),
        (4, 1, stream("", b"0 g")),
    ];
    objects.extend(more);
    objects
}

/// The rows of the hand-over's table of work in reader.rs. Each file names
/// something long many times; with less work than MAX_WORK allowed, each is
/// an error or a page after little time and memory, also where a later step
/// refuses what was done. They run in a process of their own, whose memory
/// is looked at as the app does.
#[test]
fn work_is_counted_when_it_is_done() {
    if std::env::var_os("NTPF_WORK").is_none() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "image_tests::work_is_counted_when_it_is_done", "--nocapture"])
            .env("NTPF_WORK", "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut most = 0;
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            let ps = std::process::Command::new("ps").args(["-o", "rss=", "-p", &child.id().to_string()]).output();
            let now = ps.ok().and_then(|out| String::from_utf8_lossy(&out.stdout).trim().parse::<usize>().ok()).unwrap_or(0);
            if now > most {
                most = now;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        if !status.success() {
            let output = child.wait_with_output().unwrap();
            panic!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        }
        // The files themselves are 150 MB, one of them makes it 300, and what
        // was freed does not all go back to the system: about 400 in all.
        assert!(most < 600 << 10, "{most} KB");
        return;
    }
    const MUCH: &str = "the file's streams unpack to too much data";
    // All of the page's fonts were read; the map's program is none.
    const READ: &str = "invalid Type 1 font file";
    const LONG: usize = 1_000_000;
    let refs = |count: usize, from: usize| (0..count).map(|index| format!("/X{index} {} 0 R ", from + index)).collect::<String>();
    let fonts = |program: &[u8]| fonts_at_one_place(300, 300, program, "", "");
    let properties = |count: usize, body: Vec<u8>| {
        numbered(&one_page(&format!("/Contents 4 0 R /Resources << /Properties << {} >> >>", refs(count, 10_000)), vec![(10_000, count, body)]), 0, "")
    };
    // Objects of object streams, each of a stream with a number of its own.
    let packed = |entries: &str, data: &[u8]| {
        let page = format!("/Contents 4 0 R /Resources << /Properties << {} >> >>", refs(300, 20_000));
        numbered(&one_page(&page, vec![(10_000, 300, stream(&format!("/Type /ObjStm {entries}"), data))]), 300, "")
    };
    let entries = |count: usize| "/A 1 ".repeat(count);
    let zeros = zlib(&vec![0; LONG]);
    // Fonts at one place, which share a descriptor and an encoding.
    let sharing = |name: &str, descriptor: &str, encoding: &str, program: &str| {
        let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding 6 0 R /FontDescriptor 5 0 R >>");
        let descriptor = format!("<< /Type /FontDescriptor {descriptor} >>");
        let objects = vec![(5, 1, descriptor.into()), (6, 1, format!("<< {encoding} >>").into()), (7, 1, stream(program, b"")), (10_000, 5000, font.into())];
        numbered(&one_page(&format!("/Contents 4 0 R /Resources << /Font << {} >> >>", refs(5000, 10_000)), objects), 0, "")
    };
    let refusing = "/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 9999999999 >>";
    // A small section for each /Prev, all with one long section as /XRefStm.
    let chain = |long: &[u8]| {
        let mut file = numbered(&one_page("/Contents 4 0 R", vec![]), 0, "");
        let text = String::from_utf8_lossy(&file).into_owned();
        let mut last: usize = text.lines().rev().nth(1).unwrap().parse().unwrap();
        let place = file.len();
        file.extend(long);
        for _ in 0..1000 {
            let start = file.len();
            file.extend(format!("\nxref\n0 0\ntrailer << /Root 1 0 R /Prev {last} /XRefStm {place} >>\n").bytes());
            last = start;
        }
        file.extend(format!("startxref\n{last}\n%%EOF\n").bytes());
        file
    };
    // An encrypted file's streams, whose /Crypt filter has long parameters
    // or is looked for in a long /CF.
    let filtered = |filters: &str, parameters: &str| {
        let file = encrypted("aes-128");
        let from = file.windows(9).position(|part| part == b"\n8 0 obj\n").unwrap() + 9;
        let to = from + file[from..].windows(6).position(|part| part == b"endobj").unwrap();
        let cf = from + file[from..to].windows(6).position(|part| part == b"/CF <<").unwrap() + 6;
        let own = [&file[from..cf], filters.as_bytes(), &file[cf..to]].concat();
        let streams = stream("/Filter /Crypt /DecodeParms 20 0 R", b"0 g");
        let page = page_with(&format!("/XObject << {} >>", refs(5000, 1000)), "4 0 R");
        let parameters = format!("<< {parameters} /Name /StdCF >>").into_bytes();
        updated("aes-128", &[page, (20, 1, parameters), (8, 1, own), (1000, 5000, streams)], "/Encrypt 8 0 R")
    };
    // The newest of 1000 sections has a long trailer.
    let long_trailer = {
        let mut file = chain(b"xref\n0 0\ntrailer << >>\n");
        let text = String::from_utf8_lossy(&file).into_owned();
        let last = text.lines().rev().nth(1).unwrap().to_owned();
        let start = file.len();
        file.extend(format!("xref\n0 0\ntrailer << {} /Root 1 0 R /Prev {last} >>\nstartxref\n{start}\n%%EOF\n", entries(20_000)).bytes());
        file
    };
    let rows = b"0000000000 00000 n \n".repeat(LONG / 20);
    let table = [format!("xref\n30000 {}\n", LONG / 20).as_bytes(), &rows, b"trailer << >>\n"].concat();
    let index = "50000 1000 ".repeat(1000);
    let cases: Vec<(&str, Vec<u8>, Result<(), &str>)> = vec![
        ("inflated", fonts(&stream("/Filter /FlateDecode", &zeros)), Err(MUCH)),
        ("refused by the predictor", fonts(&stream(refusing, &zeros)), Err(MUCH)),
        ("PNG predictor", fonts(&stream("/Filter /FlateDecode /DecodeParms << /Predictor 15 >>", &zeros)), Err(MUCH)),
        ("TIFF predictor", fonts(&stream("/Filter /FlateDecode /DecodeParms << /Predictor 2 >>", &zeros)), Err(MUCH)),
        ("cut off", fonts(&stream("/Filter /FlateDecode", &zeros[..zeros.len() / 2])), Err(MUCH)),
        ("LZW", fonts(&stream("/Filter /LZWDecode", &vec![0; LONG])), Err(MUCH)),
        ("after another filter", fonts(&stream("/Filter [/FlateDecode /LZWDecode]", &zeros)), Err(MUCH)),
        ("ASCII85", fonts(&stream("/Filter /ASCII85Decode", &vec![b'z'; LONG])), Err(MUCH)),
        ("hexadecimal", fonts(&stream("/Filter /ASCIIHexDecode", &vec![b'0'; LONG])), Err(MUCH)),
        ("no filter", fonts(&stream("", &vec![b' '; LONG])), Err(MUCH)),
        // Object 6 is an array of 100,000 names.
        ("list of filters", fonts(&stream("/Filter 6 0 R", &zeros)), Err(READ)),
        ("list of parameters", fonts(&stream("/Filter /FlateDecode /DecodeParms 6 0 R", &zlib(b"a"))), Err(READ)),
        ("long descriptor", fonts_at_one_place(300, 1, &stream("", b"eexec"), "", &entries(20_000)), Err(MUCH)),
        ("parameters", fonts(&stream(&format!("/Filter /FlateDecode /DecodeParms << {} >>", entries(20_000)), &zlib(b"a"))), Err(MUCH)),
        ("descriptor of unmapped fonts", sharing("Unmapped", &(entries(20_000) + "/FontFile 7 0 R"), "", ""), Err(MUCH)),
        ("encoding", sharing("CMR10", "/FontFile 7 0 R", &entries(20_000), ""), Err(MUCH)),
        ("dictionary of a /FontFile3", sharing("Unmapped", "/FontFile3 7 0 R", "", &(entries(20_000) + "/Subtype /Type1C")), Err(MUCH)),
        (
            "contents with a long dictionary",
            numbered(&one_page(&format!("/Contents [{}]", "5 0 R ".repeat(1000)), vec![(5, 1, stream(&entries(20_000), b""))]), 0, ""),
            Err(MUCH),
        ),
        ("object streams", packed("/N 1 /First 4 /Filter /FlateDecode", &zeros), Err(MUCH)),
        ("object streams refused", packed(&format!("/N 1 /First 4 {refusing}"), &zeros), Err(MUCH)),
        ("object streams' offsets", packed("/N 999999999 /First 4", &b"1 ".repeat(LONG / 2)), Err(MUCH)),
        ("object streams' objects", packed("/N 1 /First 4 /Extends 10000 0 R", &[&b"1 0 ["[..], &b"1 ".repeat(LONG / 2)].concat()), Err(MUCH)),
        ("streams in object streams", packed("/N 1 /First 4", &[&b"1 0 <<>>stream\n"[..], &vec![0; LONG], b"endstream"].concat()), Err(MUCH)),
        ("arrays", properties(300, [&b"["[..], &b"1 ".repeat(LONG / 2), b"]"].concat()), Err(MUCH)),
        ("arrays without an end", properties(300, [&b"["[..], &b"1 ".repeat(LONG / 2)].concat()), Err(MUCH)),
        ("names", properties(300, [&b"/"[..], &vec![b'a'; LONG]].concat()), Err(MUCH)),
        ("strings", properties(300, [&b"("[..], &vec![b'a'; LONG], b")"].concat()), Err(MUCH)),
        ("hexadecimal strings without an end", properties(300, [&b"<"[..], &vec![b'0'; LONG], b"("].concat()), Err(MUCH)),
        ("numbers", properties(300, vec![b'1'; LONG]), Err(MUCH)),
        ("comments", properties(300, [&b"%"[..], &vec![b'a'; LONG], b"\n1"].concat()), Err(MUCH)),
        ("dictionaries", properties(300, format!("<< {} >>", entries(LONG / 5)).into_bytes()), Err(MUCH)),
        // Searched to the file's end, and to the next `endstream`.
        ("a wrong /Length", properties(300, [&b"<< /Length 5 >>\nstream\n"[..], &vec![0; LONG], b"\nendstream"].concat()), Err(MUCH)),
        ("a long /Length", properties(300, [&b"<< /Length 99999999 >>\nstream\n"[..], &vec![0; LONG]].concat()), Err(MUCH)),
        ("sections", chain(&table), Err(MUCH)),
        ("sections after a long trailer", long_trailer, Err(MUCH)),
        ("filters of /CF", filtered(&"/A << >> ".repeat(20_000), ""), Err(MUCH)),
        ("a crypt filter's own dictionary", filtered(&format!("/Long << {} /CFM /AESV2 >> ", entries(20_000)), "/Name /Long"), Err(MUCH)),
        ("parameters of a /Crypt filter", filtered("", &entries(20_000)), Err(MUCH)),
        ("sections cut off", chain(&table[..table.len() - 30]), Err(MUCH)),
        ("section streams", chain(&[b"9 0 obj\n", &stream("/Type /XRef /W [0 0 0] /Filter /FlateDecode", &zeros)[..], b"endobj\n"].concat()), Err(MUCH)),
        (
            "section streams' rows",
            chain(&[b"9 0 obj\n", &stream(&format!("/Type /XRef /W [1 0 0] /Index [{index}] /Filter /FlateDecode"), &zeros)[..], b"endobj\n"].concat()),
            Err(MUCH),
        ),
        (
            "objects without a table",
            [&b"%PDF-1.4\n"[..], &(1..2000).map(|number| format!("{number} 0 obj (((")).collect::<String>().into_bytes(), &vec![b'a'; LONG]].concat(),
            Err(MUCH),
        ),
        ("references", properties(100_000, b"1".to_vec()), Ok(())),
        (
            "a page tree's long pages",
            {
                let mut objects = one_page("", vec![(5, 1, format!("<< /Type /Page {} >>", entries(5000)).into_bytes())]);
                objects[1].2 = format!("<< /Type /Pages /Kids [{}] >>", "5 0 R ".repeat(10_000)).into_bytes();
                numbered(&objects, 0, "")
            },
            Err(MUCH),
        ),
    ];
    let bounded = |what: &str, job: Job, expected: Result<(), &str>| {
        let start = std::time::Instant::now();
        let reply = job.run().pop().unwrap();
        let time = start.elapsed();
        println!("{what}: {time:?}");
        if let Err((_, fields)) = &reply {
            assert!(!fields[0].contains(" too ") || fields[0].contains("data: "), "{what}: {fields:?}");
        }
        match (reply, expected) {
            (Ok(_), Ok(())) => {}
            (Err((9, fields)), Err(text)) if fields[0].contains(text) => {}
            (reply, _) => panic!("{what}: {:?}", reply.map(|pdf| pdf.len())),
        }
        assert!(time.as_secs() < 20, "{what}: {time:?}");
    };
    crate::pdf::reader::TEST_WORK.with(|work| work.set(1 << 26));
    // A node of a name tree that names itself, and a long one named often.
    let names = format!("<< /Names [{}] >>", "(a) 0 ".repeat(100_000));
    for (tree, leaf) in [("<< /Kids [8 0 R 8 0 R] >>", "null"), (&*format!("<< /Kids [{}] >>", "5 0 R ".repeat(10_000)), &*names)] {
        let file = numbered(&one_page("", vec![(8, 1, tree.into()), (5, 1, leaf.into())]), 0, "");
        let file = PdfFile::parse(file.into()).unwrap();
        let start = std::time::Instant::now();
        assert_eq!(file.find_dest_page(b"b"), None);
        assert!(file.within_limits().unwrap_err().0.contains(MUCH));
        assert!(start.elapsed().as_secs() < 20);
    }
    for (what, file, expected) in cases {
        bounded(what, crate::ntpf_tests::mapped_image_job(&file, b""), expected);
    }
}

/// NTPF 1.7, part 6: with several pictures in a job, an error names the
/// damaged one, whether it is found when the object is read or when it is
/// written, and whichever place the picture has.
#[test]
fn an_error_names_the_damaged_picture_of_two() {
    let page = |contents: Vec<u8>| {
        pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /MediaBox [0 0 10 10] /Contents 4 0 R >>".to_vec(),
            contents,
        ])
    };
    let whole = page(stream("", b"0 g"));
    // Found when the picture is written.
    let cut = page(b"<< /Length 3 >>\nstream\n0 g".to_vec());
    let pixel = png((1, 1), 8, 2, 0, &[], &zlib(&[0; 4]));
    // pdfTeX's text where it copies chunks up to IEND.
    const UNENDED: &str = "writepng: reading chunk type failed";
    let damaged: [(&[u8], &str, &str); 6] = [
        (&cut, "b\u{7}\u{fc}.pdf", "missing endstream"),
        (b"%PDF-1.4\n", "b.pdf", ""),
        (&pixel[..40], "b.png", ""),
        (&pixel[..pixel.len() - 13], "b.png", UNENDED),
        (b"\xff\xd8\xff\xe0", "b.jpg", ""),
        (b"none of them", "b.pdf", ""),
    ];
    for xetex in [false, true] {
        for (data, name, what) in damaged {
            let what = if xetex && what == UNENDED { "libpng: internal error" } else { what };
            for bad in [1, 2] {
                let mut job = Job::new(4);
                job.blob(4, &whole).blob(5, data);
                job.settings(crate::ntpf_tests::Settings::default());
                if xetex {
                    let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
                    job.messages[at].1[0] = 1;
                }
                let mut marks = crate::ntpf_tests::Marks::default();
                for number in [1, 2] {
                    let (blob, name) = if number == bad { (5, name) } else { (4, "a.pdf") };
                    crate::ntpf_tests::image14(&mut job, number, blob, name, &[], 0, 0);
                    marks.image(0, 100 * crate::ntpf_tests::PT, number as i32, 6_578_176, 6_578_176);
                }
                job.page(0, &marks, None);
                job.render(0, 0, 1);
                let reply = job.run().pop().unwrap();
                let Err((code, fields)) = reply else { panic!("{xetex} {name} {what}: a PDF") };
                let text = &fields[0];
                let end = format!(": {} (image object {bad})", name.replace('\u{7}', " "));
                assert!(code == 9 && text.contains(what) && text.ends_with(&end), "{xetex} {name}: {code} {text}");
            }
        }
    }
    // The map's font for a font of the picture is written after them all.
    let font = crate::ntpf_tests::mapped_image_job(&fonts_at_one_place(1, 1, &stream("", b"a"), "", ""), b"");
    let (code, text) = error(&font);
    assert_eq!((code, text.as_str()), (9, "invalid Type 1 font file: included.pdf (image object 1)"));
}

/// A PNG without its last part, for each program as the program itself: what
/// is cut off the end, and whether pdfTeX and XeTeX's driver still take it.
/// A chunk is 4 bytes of length, 4 of name, its data and 4 of CRC.
fn cut_pngs() -> [(usize, [bool; 2], [bool; 2]); 6] {
    // (bytes cut, [copied, decoded] in pdfTeX mode, the same in XeTeX mode)
    [
        (0, [true, true], [true, true]),
        // The CRC of IEND, or a part of it.
        (1, [true, true], [false, false]),
        (4, [true, true], [false, false]),
        // IEND, and then the CRC of IDAT.
        (12, [false, true], [false, false]),
        (13, [false, false], [false, false]),
        (16, [false, false], [false, false]),
    ]
}

#[test]
fn a_png_that_is_cut_off_is_refused() {
    let srgb: &[(&[u8; 4], &[u8])] = &[(b"sRGB", b"\0")];
    let kinds = [png((1, 1), 8, 2, 0, &[], &zlib(&[0; 4])), png((1, 1), 8, 2, 0, srgb, &zlib(&[0; 4]))];
    for (cut, pdftex, xetex) in cut_pngs() {
        for (is_xetex, taken) in [(false, pdftex), (true, xetex)] {
            for (file, taken) in kinds.iter().zip(taken) {
                let reply = image_job(is_xetex, &file[..file.len() - cut], "./a.png").run().pop().unwrap();
                assert_eq!(reply.is_ok(), taken, "{cut} {is_xetex}: {reply:?}");
            }
        }
    }
}

/// The table of the test above is what the programs do.
#[test]
#[ignore = "needs TeX Live"]
fn a_png_that_is_cut_off_as_tex_live() {
    let crc = |data: &[u8]| {
        !data.iter().fold(!0u32, |crc, byte| (0..8).fold(crc ^ u32::from(*byte), |crc, _| if crc & 1 == 1 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 }))
    };
    // `png` leaves the CRCs empty.
    let checked = |mut file: Vec<u8>| {
        let mut at = 8;
        while at < file.len() {
            let end = at + 8 + u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
            let sum = crc(&file[at + 4..end]);
            file[end..end + 4].copy_from_slice(&sum.to_be_bytes());
            at = end + 4;
        }
        file
    };
    let srgb: &[(&[u8; 4], &[u8])] = &[(b"sRGB", b"\0")];
    let kinds = [png((1, 1), 8, 2, 0, &[], &zlib(&[0; 4])), png((1, 1), 8, 2, 0, srgb, &zlib(&[0; 4]))].map(checked);
    let dir = std::env::temp_dir().join(format!("novatex-pdf-cut-png-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.tex"), "\\pdfximage{a.png}\\shipout\\hbox{\\pdfrefximage\\pdflastximage}\\end").unwrap();
    std::fs::write(dir.join("x.tex"), "\\shipout\\hbox{\\XeTeXpicfile \"a.png\" }\\end").unwrap();
    let run = |program: &str, args: &[&str]| std::process::Command::new(program).args(args).current_dir(&dir).output().unwrap().status.success();
    for (cut, pdftex, xetex) in cut_pngs() {
        for (index, file) in kinds.iter().enumerate() {
            std::fs::write(dir.join("a.png"), &file[..file.len() - cut]).unwrap();
            assert_eq!(run("pdftex", &["-interaction=batchmode", "p.tex"]), pdftex[index], "pdftex {cut} {index}");
            assert!(run("xetex", &["-no-pdf", "-interaction=batchmode", "x.tex"]), "xetex {cut} {index}");
            assert_eq!(run("xdvipdfmx", &["-q", "x.xdv"]), xetex[index], "xdvipdfmx {cut} {index}");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
