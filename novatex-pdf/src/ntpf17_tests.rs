// SPDX-License-Identifier: GPL-2.0-or-later
//! NTPF 1.7. The tests marked "needs TeX Live" run XeTeX and xdvipdfmx over
//! a small document, build the job its engine would send, and compare.

use crate::ntpf16_tests::{drawn, error, fuzz, run, work_dir};
use crate::ntpf_tests::{tex_file, tfm, whatsit, Job, Marks, Settings, PT};
use crate::pdf::inflate::inflate_zlib;
use crate::wire::{self, Writer};

/// A XeTeX-mode job of `minor`, with \pdfcatalog's text.
fn job(minor: u16, catalog: &[u8], last: Option<u32>) -> Job {
    let mut job = Job::new(minor);
    job.settings(Settings { catalog, numbering: last.map(|last| (last, None)), ..Settings::default() });
    let settings = &mut job.messages.last_mut().unwrap().1;
    settings[0] = 1;
    if last.is_some() {
        // 1.4: no banner, no /Producer.
        settings.extend([0; 5]);
    }
    job
}

struct FormObject<'a> {
    attr: &'a [u8],
    resources: &'a [u8],
    index: u32,
    size: [i32; 3],
    /// The /Resources' own number, or 0.
    number: u32,
    immediate: bool,
}

impl Default for FormObject<'_> {
    fn default() -> Self {
        Self { attr: b"", resources: b"", index: 1, size: [40 * PT, 10 * PT, 3 * PT], number: 0, immediate: false }
    }
}

/// OBJECT 4 with its 1.3 fields.
fn send_form(job: &mut Job, number: u32, form: &FormObject<'_>, marks: &Marks) {
    let mut w = Writer::default();
    w.u32(number).u8(4).u32(0).bytes(form.attr).bytes(form.resources).u32(form.index);
    for size in form.size {
        w.u32(size as u32);
    }
    w.u32(form.number).u8(u8::from(form.immediate)).u32(marks.count());
    w.out.extend_from_slice(marks.bytes());
    job.send(wire::OBJECT, w);
}

/// OBJECT 1, PDF source.
fn send_raw(job: &mut Job, number: u32, text: &[u8]) {
    let mut w = Writer::default();
    w.u32(number).u8(1).u8(1).bytes(text).u8(0).bytes(b"");
    job.send(wire::OBJECT, w);
}

/// The last number of the jobs that number their objects, 11 to 15 of them
/// for two pages.
const LAST: u32 = 20;

/// PAGE; in a numbering job with its numbers of 1.1 and 1.4.
fn page(job: &mut Job, index: u32, marks: &Marks, numbered: bool) {
    let numbers = numbered.then_some((11 + 2 * index, 12 + 2 * index, (index == 0).then_some(15)));
    job.page(index, marks, numbers);
    if numbered {
        job.messages.last_mut().unwrap().1.extend([0; 8]);
    }
}

fn rules(rules: &[(i32, i32, i32, i32)]) -> Marks {
    let mut marks = Marks::default();
    for &(h, v, width, height) in rules {
        marks.rule(h * PT, v * PT, width * PT, height * PT);
    }
    marks
}

fn show(h: i32, v: i32, object: i32) -> Marks {
    let mut marks = Marks::default();
    marks.form(h * PT, v * PT, object, &Marks::default());
    marks
}

fn find(data: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    data[from..].windows(needle.len()).position(|w| w == needle).map(|at| from + at)
}

/// Each object of `pdf`: its number, its text up to `stream`, and the
/// stream unpacked; those of object streams too.
fn objects(pdf: &[u8]) -> std::collections::BTreeMap<usize, (String, String)> {
    let mut found = std::collections::BTreeMap::new();
    let mut from = 0;
    while let Some(at) = find(pdf, from, b" 0 obj") {
        let start = pdf[..at].iter().rposition(|byte| !byte.is_ascii_digit()).map_or(0, |at| at + 1);
        let end = find(pdf, at, b"endobj").unwrap();
        from = end;
        let Ok(number) = std::str::from_utf8(&pdf[start..at]).unwrap().parse::<usize>() else { continue };
        let body = &pdf[at + 6..end];
        let Some(stream) = find(body, 0, b"stream\n") else {
            found.insert(number, (String::from_utf8_lossy(body).into_owned(), String::new()));
            continue;
        };
        let text = String::from_utf8_lossy(&body[..stream]).into_owned();
        let data = inflate_zlib(&body[stream + 7..], true, 1 << 26).unwrap_or_else(|_| body[stream + 7..].to_vec());
        if text.contains("/ObjStm") {
            let first = number_after(&text, "/First").unwrap();
            let head: Vec<usize> = String::from_utf8_lossy(&data[..first]).split_whitespace().map(|field| field.parse().unwrap()).collect();
            for (index, pair) in head.chunks(2).enumerate() {
                let end = head.get(2 * index + 3).map_or(data.len(), |next| first + next);
                found.insert(pair[0], (String::from_utf8_lossy(&data[first + pair[1]..end]).into_owned(), String::new()));
            }
        }
        found.insert(number, (text, String::from_utf8_lossy(&data).into_owned()));
    }
    found
}

fn number_after(text: &str, key: &str) -> Option<usize> {
    text.split(key).nth(1)?.trim_start_matches([' ', '\n', '[']).split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The contents of the pages, in order.
fn contents(pdf: &[u8]) -> Vec<String> {
    let objects = objects(pdf);
    let pages = objects.values().filter(|(text, _)| text.contains("/Contents"));
    pages.map(|(text, _)| words(&objects[&number_after(text, "/Contents").unwrap()].1)).collect()
}

/// The font 7, Latin Modern at 10pt, from blob 1.
fn send_native(job: &mut Job) {
    let mut w = Writer::default();
    w.u64(7).bytes(b"lmroman10-regular.otf").u32(0);
    for value in [10.0f32, 1.0, 0.0, 0.0] {
        w.u32(value.to_bits());
    }
    w.u32(0x0000_00FF).u8(0).u8(0).u32(1);
    job.send(wire::NATIVE, w);
}

/// A form with native and TFM text, used on two pages, once scaled.
fn text_form_job() -> Job {
    let r10 = tfm("cmr10", None);
    let mut job = job(7, b"", None);
    job.blob(1, &tex_file("lmroman10-regular.otf").unwrap()).blob(2, &tex_file("cmr10.pfb").unwrap());
    job.font(1, &r10, &[0, 1]);
    job.type1(1, 2, None, Some("cmr10"), false, b"\0\0");
    send_native(&mut job);
    let mut inner = Marks::default();
    for (index, glyph) in [27u16, 34, 42].into_iter().enumerate() {
        inner.native(10 * index as i32 * PT, 0, 7, &[(glyph, 0)]);
    }
    for (index, code) in b"Fgx".iter().enumerate() {
        inner.glyph((30 + 10 * index as i32) * PT, 0, 1, *code);
    }
    inner.rule(0, 3 * PT, 60 * PT, PT);
    send_form(&mut job, 1, &FormObject { size: [60 * PT, 10 * PT, 3 * PT], ..FormObject::default() }, &inner);
    let mut first = Marks::default();
    first.special(PAPER).glyph(0, 0, 1, b'a').form(100 * PT, 50 * PT, 1, &Marks::default()).glyph(0, 100 * PT, 1, b'b');
    let mut second = Marks::default();
    second.special(PAPER);
    let at = (100 * PT, 80 * PT);
    whatsit(&mut second, at.0, at.1, |w| {
        w.u8(4);
    });
    whatsit(&mut second, at.0, at.1, |w| {
        w.u8(3).bytes(b"2 0 0 2");
    });
    second.form(at.0, at.1, 1, &Marks::default());
    whatsit(&mut second, at.0, at.1, |w| {
        w.u8(5);
    });
    second.native(0, 100 * PT, 7, &[(34, 0)]);
    page(&mut job, 0, &first, false);
    page(&mut job, 1, &second, false);
    job.render(0, 0, 2);
    job
}

const PAPER: &[u8] = b"pdf:pagesize width 420bp height 595bp";
const TEXT_FORM: &str = "\\font\\n=\"[lmroman10-regular.otf]\" at 10pt \\font\\r=cmr10 \\batchmode
\\def\\at#1#2#3{\\hbox to0pt{\\kern#1pt\\raise-#2pt\\hbox to0pt{#3\\hss}\\hss}}
\\def\\page#1{\\setbox1\\hbox{\\special{pdf:pagesize width 420bp height 595bp}#1}\\ht1=0pt\\dp1=0pt\\shipout\\box1 }
\\page{\\at00{\\r a}\\at{100}{50}{\\special{pdf:bxobj @f width 60pt height 10pt depth 3pt}%
\\at00{\\n A}\\at{10}0{\\n B}\\at{20}0{\\n C}\\at{30}0{\\r F}\\at{40}0{\\r g}\\at{50}0{\\r x}%
\\at03{\\vrule width60pt height1pt}\\special{pdf:exobj}\\special{pdf:uxobj @f}}\\at0{100}{\\r b}}
\\page{\\at{100}{80}{\\special{pdf:btrans scale 2}\\special{pdf:uxobj @f}\\special{pdf:etrans}}\\at0{100}{\\n B}}
";

#[test]
#[ignore = "needs TeX Live"]
fn a_form_with_text_on_two_pages_as_xdvipdfmx() {
    let dir = work_dir("form");
    std::fs::write(dir.join("t.tex"), format!("\\catcode`\\{{=1 \\catcode`\\}}=2 \\catcode`\\#=6 {TEXT_FORM}\\end\n")).unwrap();
    run(&dir, "xetex", &["-ini", "-etex", "-no-pdf", "-interaction=batchmode", "t.tex"]);
    run(&dir, "xdvipdfmx", &["-q", "-o", "t.pdf", "t.xdv"]);
    let want = std::fs::read(dir.join("t.pdf")).unwrap();
    let job = text_form_job();
    job.record("form-17");
    let got = job.pdf();
    let (a, b) = (drawn(&dir, "got", &got), drawn(&dir, "want", &want));
    assert!(a.0.iter().filter(|&&byte| byte == 0).count() > 20_000, "nothing drawn");
    assert_eq!(String::from_utf8_lossy(&a.1), String::from_utf8_lossy(&b.1));
    assert!(a.0 == b.0, "the pages differ at 600 dpi");
    // One form, both fonts in its own resources, and in the subset what
    // only it shows.
    let form: Vec<String> = objects(&got).values().filter(|(text, _)| text.contains("/Form")).map(|(text, _)| words(text)).collect();
    assert_eq!(form.len(), 1);
    assert!(form[0].contains("/Font") && form[0].contains("/BBox"), "{form:?}");
}

#[test]
fn a_form_is_written_once_and_shown_where_the_marks_say() {
    let mut job = job(7, b"", None);
    let attr = b"/Matrix [2 0 0 2 0 0] /Length 5 /Resources << /ExtGState << /G << /CA 1 >> >> >>";
    send_form(&mut job, 1, &FormObject { attr, index: 7, ..FormObject::default() }, &rules(&[(0, 0, 10, 5)]));
    page(&mut job, 0, &show(10, 20, 1), false);
    page(&mut job, 1, &show(0, 0, 1), false);
    job.render(0, 0, 2);
    let pdf = job.pdf();
    let all = objects(&pdf);
    let forms: Vec<&(String, String)> = all.values().filter(|(text, _)| text.contains("/Form")).collect();
    assert_eq!(forms.len(), 1);
    let (text, content) = (words(&forms[0].0), words(&forms[0].1));
    for part in ["/Matrix", "/BBox", "/ExtGState"] {
        assert_eq!(text.matches(part).count(), 1, "{part}: {text}");
    }
    assert!(!text.contains("/Length 5"), "{text}");
    assert!(text.replace(' ', "").contains("/BBox[0-2.98939.8519.963]"), "{text}");
    assert!(content.starts_with("0 g 0 G") || content.starts_with("0 G 0 g"), "{content}");
    let pages = contents(&pdf);
    assert_eq!(pages.len(), 2);
    assert!(pages.iter().all(|page| page.contains("cm /Fm7 Do Q")), "{pages:?}");
    // Before 1.7 it is ignored.
    job.messages[0].1[6] = 6;
    let old = job.run().pop().unwrap().unwrap();
    assert!(!objects(&old).values().any(|(text, _)| text.contains("/Form")));
}

/// Written: what is shown, `immediate`, or named by an object, a special or
/// a record, on whichever page; else not.
#[test]
fn what_names_a_form_has_it_written() {
    let run = |catalog: &[u8], immediate: bool, build: &dyn Fn(&mut Job, &mut Marks)| {
        let mut job = job(7, catalog, Some(LAST));
        send_form(&mut job, 1, &FormObject { immediate, ..FormObject::default() }, &rules(&[(0, 0, 10, 5)]));
        let (first, mut second) = (Marks::default(), Marks::default());
        build(&mut job, &mut second);
        for (index, marks) in [&first, &second].into_iter().enumerate() {
            let index = index as u32;
            job.page_object(5 + index, index as i32);
            page(&mut job, index, marks, true);
        }
        job.render(0, 0, 2);
        objects(&job.pdf()).get(&1).is_some_and(|(text, _)| text.contains("/Form"))
    };
    let nothing: &dyn Fn(&mut Job, &mut Marks) = &|_, _| {};
    assert!(!run(b"", false, nothing));
    assert!(run(b"", true, nothing));
    assert!(run(b"/Mine 1 0 R", false, nothing));
    assert!(!run(b"/Mine 11 0 R /X1 0", false, nothing));
    assert!(run(b"", false, &|job, _| send_raw(job, 3, b"<< /N 1 0 R >>")));
    assert!(run(b"", false, &|_, marks| {
        marks.special(b"pdf:put @resources << /XObject << /Mine 1 0 R >> >>");
    }));
    assert!(run(b"", false, &|_, marks| {
        marks.special(b"pdf:obj @a << /N [1 0 R] >>");
    }));
    // Through another form that is written.
    let outer = |immediate| {
        move |job: &mut Job, _: &mut Marks| send_form(job, 2, &FormObject { index: 2, immediate, ..FormObject::default() }, &show(0, 0, 1))
    };
    assert!(run(b"", false, &outer(true)));
    assert!(!run(b"", false, &outer(false)));
}

/// A form's colors, coordinates and saves are its own.
#[test]
fn a_form_does_not_change_what_is_around_it() {
    let mut inner = Marks::default();
    inner.special(b"color push rgb 1 0 0").special(b"pdf:put @resources << /ExtGState << /G << /CA 1 >> >> >>");
    whatsit(&mut inner, 0, 0, |w| {
        w.u8(4);
    });
    inner.rule(0, 0, PT, PT);
    let page = |with: bool| {
        let mut job = job(7, b"", None);
        send_form(&mut job, 1, &FormObject::default(), &inner);
        let mut marks = Marks::default();
        marks.special(b"color push rgb 0 1 0").rule(0, 0, PT, PT);
        if with {
            marks.form(0, 0, 1, &Marks::default());
        }
        marks.rule(5 * PT, 0, PT, PT).special(b"color pop").rule(9 * PT, 0, PT, PT);
        page(&mut job, 0, &marks, false);
        job.render(0, 0, 1);
        let pdf = job.pdf();
        let objects = objects(&pdf);
        let form = objects.values().find(|(text, _)| text.contains("/Form")).cloned();
        let own = objects.values().find(|(text, _)| text.contains("/MediaBox") || text.contains("/Contents")).unwrap().0.clone();
        (contents(&pdf).remove(0), form, own)
    };
    let (with, form, own) = page(true);
    let (without, none, _) = page(false);
    assert!(none.is_none() && !own.contains("ExtGState"));
    let (text, content) = form.unwrap();
    assert!(text.contains("/ExtGState"), "{text}");
    let count = |op: &str| content.split_whitespace().filter(|word| *word == op).count();
    assert_eq!(count("q"), count("Q"), "{content}");
    assert!(content.contains("1 0 0 rg"), "{content}");
    let at = with.find("/Fm1 Do Q").unwrap();
    let start = with[..at].rfind("q 1 0 0 1").unwrap();
    assert_eq!(words(&format!("{} {}", &with[..start], &with[at + 9..])), without);
}

#[test]
fn forms_that_nest_in_themselves_or_too_deep_are_refused() {
    let chain = |count: u32, last: i32| {
        let mut job = job(7, b"", None);
        for number in 1..=count {
            let inner = if number == count { show(0, 0, last) } else { show(0, 0, number as i32 + 1) };
            send_form(&mut job, number, &FormObject { index: number, ..FormObject::default() }, &inner);
        }
        page(&mut job, 0, &show(0, 0, 1), false);
        job.render(0, 0, 1);
        job
    };
    assert_eq!(error(&chain(1, 1)).0, 14);
    assert_eq!(error(&chain(3, 1)).0, 14);
    assert_eq!(error(&chain(33, 99)).0, 14);
    // 32 deep; the last shows an object that was never sent: nothing.
    let pdf = chain(32, 99).pdf();
    assert_eq!(objects(&pdf).values().filter(|(text, _)| text.contains("/Form")).count(), 32);
    // Each shows the next one twice: 2^32 ways down, but 32 forms.
    let mut job = job(7, b"", None);
    for number in 1..=32 {
        let mut inner = Marks::default();
        for _ in 0..2 {
            inner.form(0, 0, number + 1, &Marks::default());
        }
        send_form(&mut job, number as u32, &FormObject { index: number as u32, ..FormObject::default() }, &inner);
    }
    page(&mut job, 0, &show(0, 0, 1), false);
    job.render(0, 0, 1);
    assert!(job.pdf().len() < 100_000);
}

#[test]
fn a_forms_fields_are_checked() {
    let run = |form: FormObject<'_>, last: Option<u32>| {
        let mut job = job(7, b"", last);
        send_form(&mut job, 1, &form, &rules(&[(0, 0, 1, 1)]));
        if last.is_some() {
            send_raw(&mut job, 2, b"<< >>");
            job.page_object(5, 0);
        }
        page(&mut job, 0, &show(0, 0, 1), last.is_some());
        job.render(0, 0, 1);
        job.run().pop().unwrap()
    };
    for bad in [&b"/A <<"[..], b">> /B <<", b"(", b"/A"] {
        assert_eq!(run(FormObject { attr: bad, ..FormObject::default() }, None).unwrap_err().0, 14, "{bad:?}");
        assert_eq!(run(FormObject { resources: bad, ..FormObject::default() }, None).unwrap_err().0, 14, "{bad:?}");
    }
    run(FormObject { size: [i32::MAX, i32::MIN, i32::MIN], ..FormObject::default() }, None).unwrap();
    // The /Resources' number: free, and in the job.
    let numbered = |number| run(FormObject { number, ..FormObject::default() }, Some(LAST));
    let pdf = numbered(3).unwrap();
    assert!(words(&objects(&pdf)[&1].0).contains("/Resources 3 0 R"));
    for taken in [1, 2, 5, 21, u32::MAX] {
        assert_eq!(numbered(taken).unwrap_err().0, 14, "{taken}");
    }
}

/// `n 0 R` in specials, merged categories, pdf:content.
#[test]
fn specials_name_the_jobs_objects() {
    let run = |minor: u16, specials: &[&[u8]]| {
        let mut job = job(minor, b"", Some(LAST));
        send_raw(&mut job, 1, b"<< /A << /CA 0.5 >> /B 2 0 R >>");
        send_raw(&mut job, 2, b"<< /CA 0.25 >>");
        job.page_object(5, 0);
        let mut marks = Marks::default();
        for special in specials {
            marks.special(special);
        }
        page(&mut job, 0, &marks, true);
        job.render(0, 0, 1);
        job.pdf()
    };
    let page = |pdf: &[u8]| {
        let objects = objects(pdf);
        let page = words(&objects.values().find(|(text, _)| text.contains("/Contents")).unwrap().0);
        number_after(&page, "/Resources").map_or(page.clone(), |number| words(&objects[&number].0))
    };
    let one: &[u8] = b"pdf:put @resources << /ExtGState 1 0 R >>";
    let two: &[u8] = b"pdf:put @resources << /ExtGState << /A << /CA 1 >> /C << /CA 0 >> >> >>";
    assert!(page(&run(7, &[one])).contains("/ExtGState 1 0 R"));
    let merged = page(&run(7, &[one, two]));
    assert!(merged.contains(".5") && merged.contains("/B 2 0 R") && merged.contains("/C") && !merged.contains("/CA 1"), "{merged}");
    let merged = page(&run(7, &[two, one]));
    assert!(merged.contains("/CA 1") && merged.contains("/B 2 0 R") && !merged.contains(".5"), "{merged}");
    // Never sent (a free number is null), or no object of the job.
    for name in ["8 0 R", "21 0 R", "0 0 R", "1 1 R", "99999999999999999999999 0 R"] {
        let pdf = run(7, &[format!("pdf:obj @a << /Mine {name} /Next 1 >>").as_bytes()]);
        let all = objects(&pdf);
        let object = words(&all.values().find(|(text, _)| text.contains("/Next 1")).unwrap().0);
        assert!(object.contains("/Mine null") || (object.contains("/Mine 8 0 R") && all.get(&8).is_none_or(|(text, _)| text.contains("null"))), "{name}: {object}");
    }
    let shown = contents(&run(7, &[b"pdf:content 0 0 5 5 re f"])).remove(0);
    assert!(shown.contains("q 0 0 5 5 re f Q"), "{shown}");
    let old = contents(&run(6, &[b"pdf:content 0 0 5 5 re f"])).remove(0);
    assert!(!old.contains("re f"), "{old}");
}

/// Forms and specials without a font: for the fuzz test.
fn small_job() -> Job {
    let mut job = job(7, b"/Mine 3 0 R", Some(LAST));
    let mut inner = rules(&[(0, 0, 10, 5)]);
    inner.form(PT, PT, 2, &Marks::default()).special(b"color push rgb 1 0 0").special(b"pdf:put @resources << /ExtGState 4 0 R >>");
    let form = FormObject { number: 8, attr: b"/Group << /S /Transparency >> /Resources << /ExtGState << /G 4 0 R >> >>", resources: b"/Font << /F 4 0 R >>", ..FormObject::default() };
    send_form(&mut job, 1, &form, &inner);
    send_form(&mut job, 2, &FormObject { index: 2, ..FormObject::default() }, &rules(&[(1, 1, 1, 1)]));
    send_form(&mut job, 3, &FormObject { index: 3, immediate: true, ..FormObject::default() }, &show(0, 0, 2));
    send_raw(&mut job, 4, b"<< /A << /CA 0.5 >> /B 1 0 R >>");
    job.page_object(5, 0).page_object(6, 1);
    let mut marks = show(3, 4, 1);
    marks.special(b"pdf:obj @a [1 0 R 9 0 R]").special(b"pdf:put @resources << /ExtGState 4 0 R /Font << /X 1 0 R >> >>");
    marks.special(b"pdf:bcontent").form(0, 0, 3, &Marks::default()).special(b"pdf:econtent").special(b"pdf:content 1 0 0 RG");
    page(&mut job, 0, &marks, true);
    page(&mut job, 1, &show(0, 0, 1), true);
    job.render(0, 0, 2);
    job
}

#[test]
fn malformed_form_jobs_are_errors() {
    let job = small_job();
    job.record("forms-17");
    assert_eq!(objects(&job.pdf()).values().filter(|(text, _)| text.contains("/Form")).count(), 3);
    fuzz(&job, 600);
}

#[test]
fn a_job_with_forms_after_another_equals_the_job_alone() {
    let job = small_job();
    let mut twice = Job { messages: job.messages.clone() };
    twice.messages.extend(job.messages[1..].iter().cloned());
    let replies = twice.run();
    assert_eq!(replies.len(), 2);
    assert!(replies[0] == replies[1]);
}

// ActualText.

/// The /ActualText strings of a content stream, with escapes resolved.
fn actual_texts(content: &[u8]) -> Vec<Vec<u8>> {
    let mut texts = Vec::new();
    let mut at = 0;
    while let Some(start) = find(content, at, b"/ActualText (") {
        at = start + 13;
        let mut text = Vec::new();
        while content[at] != b')' {
            if content[at] == b'\\' && content[at + 1].is_ascii_digit() {
                text.push(u8::from_str_radix(std::str::from_utf8(&content[at + 1..at + 4]).unwrap(), 8).unwrap());
                at += 4;
                continue;
            }
            at += usize::from(content[at] == b'\\');
            text.push(content[at]);
            at += 1;
        }
        texts.push(text);
    }
    texts
}

/// What a reader makes of a PDF text string.
fn units(string: &[u8]) -> Vec<u16> {
    match string {
        [0xFE, 0xFF, rest @ ..] => rest.chunks(2).map(|unit| u16::from_be_bytes([unit[0], unit[1]])).collect(),
        _ => string.iter().map(|&byte| u16::from(byte)).collect(),
    }
}

/// The unpacked content of the only page.
fn content(pdf: &[u8]) -> Vec<u8> {
    let mut from = 0;
    while let Some(start) = find(pdf, from, b"stream\n") {
        from = start + 7;
        if let Ok(data) = inflate_zlib(&pdf[from..], true, 1 << 26) {
            if find(&data, 0, b" BT ").is_some() || find(&data, 0, b"BDC").is_some() {
                return data;
            }
        }
    }
    panic!("no page");
}

fn text_job(minor: u16, build: impl FnOnce(&mut Marks)) -> Job {
    let mut job = job(minor, b"", None);
    job.blob(1, &tex_file("lmroman10-regular.otf").unwrap());
    send_native(&mut job);
    let mut marks = Marks::default();
    build(&mut marks);
    page(&mut job, 0, &marks, false);
    job.render(0, 0, 1);
    job
}

/// XeTeX's own texts (\\XeTeXgenerateactualtext), through our XDV reader
/// and xdvipdfmx: the same page, but for the way the strings are escaped.
#[test]
#[ignore = "needs TeX Live"]
fn actual_text_as_xdvipdfmx() {
    let dir = work_dir("actual");
    let text = "office a(b)c\\char`\\\\ \\char\"E9\\char\"A1 \\char\"2013z\\char\"1D400 y \\hbox{\\char\"D800 q} \\vrule height3pt \\char\"201C";
    let tex = "\\font\\n=\"[lmroman10-regular.otf]\" at 10pt \\XeTeXgenerateactualtext=1 \\shipout\\hbox{\\special{pdf:pagesize width 420bp height 595bp}\\n ";
    std::fs::write(dir.join("t.tex"), format!("\\catcode`\\{{=1 \\catcode`\\}}=2 \\batchmode {tex}{text}}}\\end\n")).unwrap();
    run(&dir, "xetex", &["-ini", "-etex", "-no-pdf", "-interaction=batchmode", "t.tex"]);
    run(&dir, "xdvipdfmx", &["-q", "-o", "t.pdf", "t.xdv"]);
    let want = content(&std::fs::read(dir.join("t.pdf")).unwrap());
    let got = content(&crate::pdf::xdv::tests::xdv_to_pdf(&std::fs::read(dir.join("t.xdv")).unwrap()));
    assert!(actual_texts(&got).len() > 3, "{}", String::from_utf8_lossy(&got));
    assert_eq!(actual_texts(&got), actual_texts(&want));
    let shape = |content: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        for (index, part) in String::from_utf8_lossy(content).split("/ActualText (").enumerate() {
            out.extend(if index == 0 { part } else { part.split_once(") >> BDC").unwrap().1 }.bytes());
        }
        out
    };
    assert_eq!(String::from_utf8_lossy(&shape(&got)), String::from_utf8_lossy(&shape(&want)));
}

#[test]
#[ignore = "needs TeX Live"]
fn actual_text_of_a_mark() {
    let office: Vec<u16> = "office".encode_utf16().collect();
    let texts: &[&[u16]] = &[&office, &[0x28, 0x5C, 0x29, 1, 0xE9], &[0], &[0x18], &[0x7F, 0x61], &[0xAD], &[0xFE, 0xFF, 0x41], &[0xEF, 0xBB, 0xBF], &[0xD835, 0xDC00], &[0xD800], &[0x4E2D; 65535]];
    let job = text_job(7, |marks| {
        for text in texts {
            // Clusters of 0, and a text without a glyph.
            marks.native_text(0, 0, 7, &[(27, 0), (34, 10 * PT)], text).native_text(0, 0, 7, &[], text);
        }
        marks.native(0, 0, 7, &[(42, 0)]);
    });
    let pdf = job.pdf();
    let page = content(&pdf);
    let got: Vec<Vec<u16>> = actual_texts(&page).iter().map(|text| units(text)).collect();
    let want: Vec<Vec<u16>> = texts.iter().flat_map(|text| [text.to_vec(), text.to_vec()]).collect();
    assert!(got == want);
    assert_eq!(actual_texts(&page)[0], b"office");
    let plain = String::from_utf8_lossy(&page);
    assert_eq!(plain.matches("BDC").count(), plain.matches("EMC").count());
    let dir = work_dir("actual-mark");
    let read = |text: &[u16]| {
        let pdf = text_job(7, |marks| {
            marks.native_text(0, 20 * PT, 7, &[(27, 0), (34, 10 * PT)], text);
        })
        .pdf();
        String::from_utf8(drawn(&dir, "t", &pdf).1).unwrap().trim().to_owned()
    };
    assert_eq!(read(&office), "office");
    assert_eq!(read(&"中文 é".encode_utf16().collect::<Vec<_>>()), "中文 é");
}

#[test]
#[ignore = "needs TeX Live"]
fn malformed_actual_text_is_an_error() {
    let one = |minor: u16, text: &[u16]| text_job(minor, |marks| { marks.native_text(0, 0, 7, &[(27, 0)], text); });
    assert_eq!(error(&one(7, &[])).0, 14);
    assert_eq!(error(&one(7, &[0x41; 65536])).0, 14);
    assert_eq!(error(&one(6, &[0x41])).0, 14);
    fuzz(&one(7, &[0x41, 0x28, 0xD800]), 200);
}
