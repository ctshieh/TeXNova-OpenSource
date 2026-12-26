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

pub(crate) struct FormObject<'a> {
    pub(crate) attr: &'a [u8],
    pub(crate) resources: &'a [u8],
    pub(crate) index: u32,
    pub(crate) size: [i32; 3],
    /// The /Resources' own number, or 0.
    pub(crate) number: u32,
    pub(crate) immediate: bool,
}

impl Default for FormObject<'_> {
    fn default() -> Self {
        Self { attr: b"", resources: b"", index: 1, size: [40 * PT, 10 * PT, 3 * PT], number: 0, immediate: false }
    }
}

/// OBJECT 4 with its 1.3 fields.
pub(crate) fn send_form(job: &mut Job, number: u32, form: &FormObject<'_>, marks: &Marks) {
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
pub(crate) fn objects(pdf: &[u8]) -> std::collections::BTreeMap<usize, (String, String)> {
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

/// The font 7, Latin Modern at 10pt, from blob 1 (or the font that is).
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

// Interword spaces, engine 0.

/// The text of a content stream in its order: hexadecimal and literal
/// strings, with `_` for a string of one space shown by `( )Tj`.
fn shown(content: &str) -> String {
    let mut text = String::new();
    let bytes = content.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'(' if content[at..].starts_with("( )Tj") || content[at..].starts_with("( )]TJ") => {
                text.push('_');
                at += 3;
            }
            b'(' => {
                let end = at + content[at..].find(')').unwrap();
                text.push_str(&content[at + 1..end]);
                at = end + 1;
            }
            b'<' => {
                let end = at + content[at..].find('>').unwrap();
                for code in (at + 1..end).step_by(2) {
                    text.push(char::from(u8::from_str_radix(&content[code..code + 2], 16).unwrap()));
                }
                at = end + 1;
            }
            _ => at += 1,
        }
    }
    text
}

fn spacing(marks: &mut Marks, kind: u8) {
    whatsit(marks, 0, 0, |w| {
        w.u8(kind);
        if kind == 6 {
            w.u32(0);
        }
    });
}

pub(crate) fn fake_space(marks: &mut Marks, h: i32, v: i32) {
    whatsit(marks, h, v, |w| {
        w.u8(8).u32(0);
    });
}

const SPACED: &[(&str, i32)] = &[("cmr10", 10 * PT), ("cmbx12", 12 * PT), ("cmr5", 5 * PT), ("cmtt10", 10 * PT), ("cmti10", 50 * PT), ("cmsy10", 10 * PT), ("cmr10", 2 * PT)];

/// Gaps around each font's threshold, on lines of one font, then changes of
/// font, height and state, a form, and a second page: as pdfTeX.
#[test]
#[ignore = "needs TeX Live"]
fn interword_spaces_as_pdftex() {
    let dir = work_dir("spaces");
    let mut job = Job::new(7);
    job.settings(Settings::default());
    let mut tex = String::from("\\catcode`\\{=1 \\catcode`\\}=2 \\pdfoutput=1 \\pdfcompresslevel=0 \\pdfobjcompresslevel=0 \\pdfpagewidth=600pt \\pdfpageheight=800pt \\pdfhorigin=0pt \\pdfvorigin=0pt \\batchmode ");
    let mut fonts = Vec::new();
    for (index, &(name, size)) in SPACED.iter().enumerate() {
        let id = index as u32 + 1;
        let font = tfm(name, Some(size));
        // One name for each PDF font.
        let first = SPACED.iter().position(|(other, _)| *other == name).unwrap() as u32 + 1;
        job.blob(id, &tex_file(&format!("{name}.pfb")).unwrap());
        job.font(id, &font, &[0, first]);
        job.type1(id, id, None, Some(name), false, b"\0\0");
        tex.push_str(&format!("\\font\\f{}={name} at {size}sp ", char::from(b'a' + index as u8)));
        fonts.push(font);
    }
    // Each line: (font, gap before, raised by, character).
    let mut lines: Vec<Vec<(usize, i32, i32, u8)>> = Vec::new();
    for (index, font) in fonts.iter().enumerate() {
        let limit = font.parameter(2).unwrap() - font.parameter(4).unwrap() - 6578;
        let unit = SPACED[index].1 / 1000;
        for around in [-2, 2] {
            lines.push((0..12).map(|step| (index, if step == 0 { 0 } else { limit + around * unit + (step - 6) * unit / 5 }, 0, b'a' + step as u8)).collect());
        }
        lines.push([0, 0, PT, -PT, 5 * PT, 60 * PT].iter().map(|&gap| (index, gap, 0, b'A')).collect());
    }
    lines.push(vec![(0, 0, 0, b'a'), (1, 5 * PT, 0, b'b'), (0, 5 * PT, 0, b'c'), (2, 2 * PT, 0, b'd'), (1, 2 * PT, 0, b'e'), (0, 5 * PT, PT, b'f'), (0, 5 * PT, 0, b'g'), (0, 5 * PT, 10, b'h'), (5, 5 * PT, 0, b'i'), (0, 5 * PT, 0, b'j'), (0, 340 * PT, 0, b'k')]);
    let top = |line: usize| 25 * (line as i32 + 1) * PT;
    let set = |lines: &[Vec<(usize, i32, i32, u8)>], marks: &mut Marks, tex: &mut String| {
        for (index, line) in lines.iter().enumerate() {
            let mut h = 0;
            tex.push_str(&format!("\\hbox to0pt{{\\raise-{}sp\\hbox{{", top(index)));
            for &(font, gap, raise, code) in line {
                h += gap;
                marks.glyph(h, top(index) - raise, font as u32 + 1, code);
                h += fonts[font].glyph(code).unwrap().width;
                tex.push_str(&format!("\\kern{gap}sp\\raise{raise}sp\\hbox{{\\f{}\\char{code} }}", char::from(b'a' + font as u8)));
            }
            tex.push_str("}\\hss}");
        }
    };
    let mut inner = Marks::default();
    let form_lines = [vec![(0, 0, 0, b'x'), (0, 5 * PT, 0, b'y')]];
    tex.push_str("\\setbox2\\hbox{");
    set(&form_lines, &mut inner, &mut tex);
    tex.push_str(&format!("\\hskip100pt}}\\ht2=40pt\\dp2=0pt\\immediate\\pdfxform2 "));
    let (first, second) = (&lines[..], &lines[..2]);
    let mut pages = Vec::new();
    for (index, part) in [first, second, second].into_iter().enumerate() {
        let mut marks = Marks::default();
        tex.push_str("\\setbox1\\hbox{");
        // On on the first page; off after a line of the second.
        if index == 0 {
            spacing(&mut marks, 6);
            tex.push_str("\\pdfinterwordspaceon ");
        }
        set(part, &mut marks, &mut tex);
        if index == 1 {
            spacing(&mut marks, 7);
            tex.push_str("\\pdfinterwordspaceoff ");
            set(part, &mut marks, &mut tex);
        }
        tex.push_str("}\\ht1=0pt\\dp1=0pt\\shipout\\box1 ");
        pages.push(marks);
    }
    std::fs::write(dir.join("t.tex"), format!("{tex}\\end\n")).unwrap();
    run(&dir, "pdftex", &["-ini", "-etex", "-interaction=batchmode", "t.tex"]);
    for (index, marks) in pages.iter().enumerate() {
        let mut w = Writer::default();
        w.u32(index as u32).u32(0).u32(0);
        w.u8(1).u32((600 * PT) as u32).u32((800 * PT) as u32).u32(0).u32(0).bytes(b"").bytes(b"");
        w.u32(marks.count()).out.extend_from_slice(marks.bytes());
        w.u32(0);
        job.send(wire::PAGE, w);
    }
    job.render(0, 0, 3);
    job.record("spaces-17");
    let got = job.pdf();
    let want = std::fs::read(dir.join("t.pdf")).unwrap();
    let streams = |pdf: &[u8]| -> Vec<String> {
        objects(pdf).values().filter(|(_, data)| data.contains(" Tf") && data.contains(" Td")).map(|(_, data)| shown(data)).filter(|text| !text.starts_with('x')).collect()
    };
    let (a, b) = (streams(&got), streams(&want));
    assert_eq!(a.len(), 3);
    assert!(a[0].matches('_').count() > 40, "{a:?}");
    assert_eq!(a, b);
    let (a, b) = (drawn(&dir, "got", &got), drawn(&dir, "want", &want));
    assert!(a.0.iter().filter(|&&byte| byte == 0).count() > 20_000, "nothing drawn");
    assert!(a.0 == b.0, "the pages differ at 600 dpi");
    // The state goes on to a range that starts later.
    let pages: Vec<String> = [(1, 2), (2, 3)].iter().map(|&(start, end)| {
        job.messages.pop();
        job.render(0, start, end);
        streams(&job.pdf()).remove(0)
    }).collect();
    assert_eq!(pages, streams(&want)[1..]);
}

/// The space font: there only when used, in a form's resources too.
#[test]
#[ignore = "needs TeX Live"]
fn a_space_font_of_its_own() {
    let r10 = tfm("cmr10", None);
    let run = |minor: u16, build: &dyn Fn(&mut Marks), inner: &Marks| {
        let mut job = Job::new(minor);
        job.settings(Settings::default());
        job.blob(1, &tex_file("cmr10.pfb").unwrap());
        job.font(1, &r10, &[0, 1]);
        job.type1(1, 1, None, Some("cmr10"), false, b"\0\0");
        let mut marks = Marks::default();
        build(&mut marks);
        if inner.count() > 0 {
            send_form(&mut job, 1, &FormObject::default(), inner);
            marks.form(0, 100 * PT, 1, inner);
        }
        job.page(0, &marks, None);
        job.render(0, 0, 1);
        job
    };
    let words = |marks: &mut Marks| {
        marks.glyph(0, 20 * PT, 1, b'a').glyph(10 * PT, 20 * PT, 1, b'b').glyph(0, 40 * PT, 1, b'c');
    };
    let count = |pdf: &[u8]| objects(pdf).values().filter(|(text, _)| text.contains("/Type3")).count();
    let none = Marks::default();
    let on = |marks: &mut Marks| {
        spacing(marks, 6);
        words(marks);
    };
    let pdf = run(7, &on, &none).pdf();
    assert_eq!(count(&pdf), 1);
    let dir = work_dir("space-font");
    assert_eq!(String::from_utf8_lossy(&drawn(&dir, "t", &pdf).1).trim(), "a b\nc");
    // Off again: the bytes of a job without them.
    let plain = run(7, &words, &none).pdf();
    assert_eq!(count(&plain), 0);
    assert!(plain == run(7, &|marks| { spacing(marks, 6); spacing(marks, 7); words(marks); }, &none).pdf());
    // Only in a form.
    let mut inner = Marks::default();
    inner.glyph(0, 5 * PT, 1, b'x').glyph(10 * PT, 5 * PT, 1, b'y');
    let pdf = run(7, &|marks| spacing(marks, 6), &inner).pdf();
    let all = objects(&pdf);
    assert!(all.values().any(|(text, _)| text.contains("/Form") && text.contains("/F0 ")), "{all:?}");
    assert!(!all.values().any(|(text, _)| text.contains("/Type /Page ") && text.contains("/F0 ")));
    // Fake spaces: alone, between glyphs and at another height.
    let pdf = run(7, &|marks| {
        marks.glyph(0, 20 * PT, 1, b'a');
        fake_space(marks, 5 * PT, 20 * PT);
        marks.glyph(5 * PT, 20 * PT, 1, b'b');
        fake_space(marks, 0, 60 * PT);
    }, &none).pdf();
    let page = contents(&pdf).remove(0);
    assert_eq!(shown(&page), "a_b_");
    assert!(page.contains("4.981 0.000 Td"), "{page}");
    // PDFKit reads "a b", though a and b touch, by the font's descriptor.
    std::fs::write(dir.join("fake.pdf"), &pdf).unwrap();
    assert!(objects(&pdf).values().any(|(text, _)| text.contains("/Type3") && text.contains("/FontDescriptor ")));
    // Before 1.7, and with a font of the job: errors.
    assert_eq!(error(&run(6, &on, &none)).0, 14);
    assert_eq!(error(&run(7, &|marks| whatsit(marks, 0, 0, |w| { w.u8(6).u32(1); }), &none)).0, 14);
    fuzz(&run(7, &on, &inner), 300);
}

// The specials pdf:bxobj, pdf:exobj and pdf:uxobj, in any minor version.

const SHADING: &[u8] = b"pdf:put @resources << /Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 60 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >>";
const MASK: &[u8] = b"pdf:put @resources << /ExtGState << /M << /SMask << /S /Luminosity /G @mask >> >> /N << /SMask /None >> >> >>";

/// The marks of a document of two pages: a fading as TikZ sets it, and a
/// form with text, a form in it and a color, shown scaled and on both.
fn special_marks(font: &crate::font::Font) -> [Marks; 2] {
    let text = |marks: &mut Marks, h: i32, v: i32, text: &[u8]| {
        let mut h = h * PT;
        for &code in text {
            marks.glyph(h, v * PT, 1, code);
            h += font.glyph(code).unwrap().width;
        }
    };
    let mut first = Marks::default();
    first.special(PAPER);
    first.special_at(50 * PT, 60 * PT, b"pdf:bxobj @mask width 60bp height 40bp");
    first.special_at(50 * PT, 60 * PT, SHADING);
    first.special_at(50 * PT, 60 * PT, b"pdf:literal direct /Sh sh");
    first.special_at(50 * PT, 60 * PT, b"pdf:exobj << /Group << /S /Transparency /CS /DeviceGray >> >>");
    first.special_at(100 * PT, 100 * PT, MASK);
    first.special_at(100 * PT, 100 * PT, b"pdf:literal /M gs 0 0 60 40 re f /N gs");
    first.special_at(20 * PT, 50 * PT, b"color push rgb 1 0 0");
    first.special_at(20 * PT, 50 * PT, b"pdf:bxobj @t width 60pt height 20pt depth 3pt");
    text(&mut first, 20, 50, b"Mask");
    first.special_at(50 * PT, 50 * PT, b"pdf:bxobj @in bbox -5 -5 12 12");
    text(&mut first, 50, 50, b"in");
    first.special_at(60 * PT, 50 * PT, b"pdf:exobj");
    first.special_at(45 * PT, 45 * PT, b"pdf:uxobj @in rotate 30");
    first.rule(20 * PT, 53 * PT, 60 * PT, PT);
    first.special_at(80 * PT, 50 * PT, b"pdf:exobj");
    first.special_at(20 * PT, 50 * PT, b"color pop");
    first.special_at(20 * PT, 160 * PT, b"pdf:uxobj @t");
    first.special_at(20 * PT, 220 * PT, b"pdf:uxobj @t width 120pt");
    first.special_at(20 * PT, 300 * PT, b"pdf:uxobj @t matrix 1 .2 .3 1 5 7");
    text(&mut first, 0, 0, b"End");
    let mut second = Marks::default();
    second.special(PAPER);
    second.special_at(20 * PT, 160 * PT, b"pdf:uxobj @t");
    second.special_at(100 * PT, 100 * PT, MASK);
    second.special_at(100 * PT, 100 * PT, b"pdf:literal /M gs 0 0 60 40 re f /N gs");
    [first, second]
}

const SPECIAL_FORMS: &str = "\\font\\r=cmr10 \\r \\batchmode
\\def\\at#1#2#3{\\hbox to0pt{\\kern#1pt\\raise-#2pt\\hbox to0pt{#3\\hss}\\hss}}\\def\\s#1{\\special{#1}}
\\def\\page#1{\\setbox1\\hbox{\\s{pdf:pagesize width 420bp height 595bp}#1}\\ht1=0pt\\dp1=0pt\\shipout\\box1 }
\\def\\fade{\\at{100}{100}{\\s{MASK}\\s{pdf:literal /M gs 0 0 60 40 re f /N gs}}}
\\page{\\at{50}{60}{\\s{pdf:bxobj @mask width 60bp height 40bp}\\s{SHADING}\\s{pdf:literal direct /Sh sh}\\s{pdf:exobj << /Group << /S /Transparency /CS /DeviceGray >> >>}}\\fade
\\at{20}{50}{\\s{color push rgb 1 0 0}\\s{pdf:bxobj @t width 60pt height 20pt depth 3pt}\\at00{Mask}\\at{30}0{\\s{pdf:bxobj @in bbox -5 -5 12 12}in\\s{pdf:exobj}}\\at{25}{-5}{\\s{pdf:uxobj @in rotate 30}}\\at03{\\vrule width60pt height1pt}\\s{pdf:exobj}\\s{color pop}}%
\\at{20}{160}{\\s{pdf:uxobj @t}}\\at{20}{220}{\\s{pdf:uxobj @t width 120pt}}\\at{20}{300}{\\s{pdf:uxobj @t matrix 1 .2 .3 1 5 7}}\\at00{End}}
\\page{\\at{20}{160}{\\s{pdf:uxobj @t}}\\fade}
";

#[test]
#[ignore = "needs TeX Live"]
fn special_forms_as_xdvipdfmx() {
    let dir = work_dir("special-forms");
    let tex = SPECIAL_FORMS.replace("MASK", std::str::from_utf8(MASK).unwrap()).replace("SHADING", std::str::from_utf8(SHADING).unwrap());
    std::fs::write(dir.join("t.tex"), format!("\\catcode`\\{{=1 \\catcode`\\}}=2 \\catcode`\\#=6 {tex}\\end\n")).unwrap();
    run(&dir, "xetex", &["-ini", "-etex", "-no-pdf", "-interaction=batchmode", "t.tex"]);
    run(&dir, "xdvipdfmx", &["-q", "-o", "t.pdf", "t.xdv"]);
    let want = drawn(&dir, "want", &std::fs::read(dir.join("t.pdf")).unwrap());
    let r10 = tfm("cmr10", None);
    for minor in [5, 7] {
        let mut job = job(minor, b"", None);
        job.blob(2, &tex_file("cmr10.pfb").unwrap());
        job.font(1, &r10, &[0, 1]);
        job.type1(1, 2, None, Some("cmr10"), false, b"\0\0");
        for (index, marks) in special_marks(&r10).iter().enumerate() {
            page(&mut job, index as u32, marks, false);
        }
        job.render(0, 0, 2);
        job.record(&format!("special-forms-{minor}"));
        let got = drawn(&dir, "got", &job.pdf());
        assert!(got.0.iter().filter(|&&byte| byte < 200).count() > 40_000, "nothing drawn");
        assert_eq!(String::from_utf8_lossy(&got.1), String::from_utf8_lossy(&want.1));
        assert!(got.0 == want.0, "the pages differ at 600 dpi");
        // The second page alone, its forms from the first.
        job.messages.pop();
        job.render(0, 1, 2);
        let second = drawn(&dir, "second", &job.pdf());
        assert!(want.0.ends_with(&second.0), "the second page alone differs");
    }
}

/// Every kind of mark in such a form looks as it does on the page.
#[test]
#[ignore = "needs TeX Live"]
fn a_special_form_holds_every_mark() {
    let dir = work_dir("special-marks");
    let draw = |name: &str, in_form: bool| {
        let mut job = job(7, b"", None);
        job.blob(1, &tex_file("lmroman10-regular.otf").unwrap());
        job.blob(2, &tex_file("cmr10.pfb").unwrap());
        job.font(1, &tfm("cmr10", None), &[0, 1]);
        job.type1(1, 2, None, Some("cmr10"), false, b"\0\0");
        send_native(&mut job);
        job.blob(3, &crate::image_tests::page_file(crate::image_tests::stream("", b".5 g 0 0 6 6 re f"), 1));
        crate::ntpf_tests::image14(&mut job, 2, 3, "./a.pdf", &[], 0, 0);
        // 1.5: no resource prefix, no matrix.
        job.messages.last_mut().unwrap().1.extend([0, 0]);
        send_form(&mut job, 1, &FormObject::default(), &rules(&[(0, 0, 10, 5)]));
        let mut marks = Marks::default();
        marks.special(PAPER);
        if in_form {
            marks.special_at(30 * PT, 90 * PT, b"pdf:bxobj @f bbox -100 -300 300 300");
        }
        marks.glyph(40 * PT, 80 * PT, 1, b'a').native(50 * PT, 80 * PT, 7, &[(34, 0)]).rule(60 * PT, 80 * PT, 5 * PT, 5 * PT);
        marks.image(80 * PT, 80 * PT, 2, 20 * PT, 20 * PT).form(110 * PT, 80 * PT, 1, &Marks::default());
        marks.special_at(40 * PT, 120 * PT, b"pdf:content 0 0 10 10 re f");
        marks.literal(60 * PT, 120 * PT, b"0 0 10 5 re f");
        whatsit(&mut marks, 80 * PT, 120 * PT, |w| {
            w.u8(4);
        });
        whatsit(&mut marks, 80 * PT, 120 * PT, |w| {
            w.u8(3).bytes(b"0 1 -1 0");
        });
        marks.glyph(80 * PT, 120 * PT, 1, b'R');
        whatsit(&mut marks, 80 * PT, 120 * PT, |w| {
            w.u8(5);
        });
        if in_form {
            marks.special(b"pdf:exobj").special_at(30 * PT, 90 * PT, b"pdf:uxobj @f");
        }
        page(&mut job, 0, &marks, false);
        job.render(0, 0, 1);
        let pdf = job.pdf();
        let forms = objects(&pdf).values().filter(|(text, _)| text.contains("/Form")).count();
        (forms, drawn(&dir, name, &pdf))
    };
    let ((forms, a), (one_more, b)) = (draw("page", false), draw("form", true));
    assert_eq!(one_more, forms + 1);
    assert!(a.0.iter().filter(|&&byte| byte == 0).count() > 5_000, "nothing drawn");
    assert_eq!(a.1, b.1);
    assert!(a.0 == b.0, "the pages differ at 600 dpi");
}

/// Forms that are not closed, not known, made twice or nest too deep.
#[test]
fn special_forms_that_are_wrong_are_left_out() {
    let build = |specials: &[&[u8]]| {
        let mut job = job(5, b"", None);
        let mut marks = Marks::default();
        marks.special(PAPER);
        for (index, special) in specials.iter().enumerate() {
            marks.special(special).rule(0, (index as i32 + 1) * PT, PT, PT);
        }
        page(&mut job, 0, &marks, false);
        job.render(0, 0, 1);
        job
    };
    let begin: &[u8] = b"pdf:bxobj @f width 10bp height 10bp";
    let forms = |pdf: &[u8]| -> Vec<String> { objects(pdf).values().filter(|(text, _)| text.contains("/Form")).map(|(_, data)| words(data)).collect() };
    let lines = |content: &str| content.matches(" l S").count();
    let run = |specials: &[&[u8]]| {
        let pdf = build(specials).pdf();
        (lines(&contents(&pdf)[0]), forms(&pdf).iter().map(|form| lines(form)).collect::<Vec<usize>>(), contents(&pdf)[0].matches(" Do").count())
    };
    assert_eq!(run(&[b"pdf:code", begin, b"pdf:code", b"pdf:exobj", b"pdf:uxobj @f", b"pdf:uxobj @f"]), (4, vec![2], 2));
    // No exobj: lost with what is in it. No bxobj: nothing happens.
    assert_eq!(run(&[b"pdf:code", begin, b"pdf:code"]), (1, vec![], 0));
    assert_eq!(run(&[b"pdf:exobj", b"pdf:uxobj @f"]), (2, vec![], 0));
    // Without a size, or a name: no form.
    for wrong in [&b"pdf:bxobj @f"[..], b"pdf:bxobj @f width 0bp height 5bp", b"pdf:bxobj width 5bp height 5bp", b"pdf:bxobj @f bbox 1 2 3"] {
        assert_eq!(run(&[wrong, b"pdf:exobj", b"pdf:uxobj @f"]), (3, vec![], 0));
    }
    // The first of a name stays.
    assert_eq!(run(&[begin, b"pdf:exobj", begin, b"pdf:code", b"pdf:exobj", b"pdf:uxobj @f"]), (3, vec![1], 1));
    // 40 deep: 32 forms, each with one line; the outermost has the name
    // its insides took first, so it is lost, with all but the innermost.
    let mut deep = vec![begin; 40];
    deep.extend([&b"pdf:exobj"[..]; 40]);
    deep.push(b"pdf:uxobj @f");
    let (page, inner, shown) = run(&deep);
    assert_eq!((page, inner.len(), shown), (2, 1, 1));
    fuzz(&build(&[begin, b"pdf:uxobj @f width 5bp", b"pdf:exobj << /A 1 >>", b"pdf:uxobj @f scale 2"]), 300);
}

/// A form's /Resources take no number that an image brings for a part of
/// it: written over it, the image's /ExtGState would be the form's
/// resources.
#[test]
fn a_forms_resources_and_an_images_parts() {
    use crate::image_tests::stream;
    let file = crate::image_tests::pdf(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /MediaBox [0 0 10 10] /Contents 4 0 R /Resources << /ExtGState 5 0 R >> >>".to_vec(),
        stream("", b"/A gs 0 0 6 6 re f"),
        b"<< /A << /CA 0.5 >> >>".to_vec(),
    ]);
    let run = |number: u32| {
        let mut job = job(7, b"", Some(LAST));
        job.blob(3, &file);
        crate::ntpf_tests::image14(&mut job, 1, 3, "./a.pdf", &[17], 0, 0);
        job.messages.last_mut().unwrap().1.extend([0, 0]);
        send_form(&mut job, 2, &FormObject { number, ..FormObject::default() }, &rules(&[(0, 0, 1, 1)]));
        job.page_object(5, 0);
        let mut marks = show(0, 0, 2);
        marks.image(0, 50 * PT, 1, PT, PT);
        page(&mut job, 0, &marks, true);
        job.render(0, 0, 1);
        job.run().pop().unwrap()
    };
    let all = objects(&run(16).unwrap());
    assert!(all[&17].0.contains("/CA 0.5") && words(&all[&2].0).contains("/Resources 16 0 R"), "{all:?}");
    assert_eq!(run(17).unwrap_err().0, 14);
}

/// Forms and images of the prefix /Fm share its numbers.
#[test]
fn an_index_is_of_one_form() {
    let run = |second: u32, image: Option<(u32, u8)>| {
        let mut job = job(7, b"", None);
        for (number, index) in [(1, 1), (2, second)] {
            send_form(&mut job, number, &FormObject { index, ..FormObject::default() }, &rules(&[(0, 0, 1, 1)]));
        }
        if let Some((index, prefix)) = image {
            job.blob(3, &crate::image_tests::page_file(crate::image_tests::stream("", b""), 1));
            crate::ntpf_tests::image14(&mut job, 3, 3, "./a.pdf", &[], 0, 0);
            let payload = &mut job.messages.last_mut().unwrap().1;
            // After number, kind and the empty attr.
            payload[9..13].copy_from_slice(&index.to_le_bytes());
            payload.extend([prefix, 0]);
        }
        page(&mut job, 0, &show(0, 0, 1), false);
        job.render(0, 0, 1);
        job.run().pop().unwrap().map_err(|error| error.0).map(|_| ())
    };
    assert_eq!([run(2, None), run(1, None)], [Ok(()), Err(14)]);
    assert_eq!([run(2, Some((3, 1))), run(2, Some((2, 0))), run(2, Some((2, 1)))], [Ok(()), Ok(()), Err(14)]);
}

/// Two large dictionaries of the job put in turn, by many specials.
#[test]
fn dictionaries_are_merged_once() {
    let mut job = job(7, b"", Some(LAST));
    for number in [1, 2] {
        let entries: String = (0..20_000).map(|i| format!("/K{number}x{i} 0 ")).collect();
        send_raw(&mut job, number, format!("<< {entries} >>").as_bytes());
    }
    job.page_object(5, 0);
    let mut marks = Marks::default();
    for _ in 0..2_000 {
        marks.special(b"pdf:put @resources << /ExtGState 1 0 R >>").special(b"pdf:put @resources << /ExtGState 2 0 R >>");
    }
    page(&mut job, 0, &marks, true);
    job.render(0, 0, 1);
    let began = std::time::Instant::now();
    let all = objects(&job.pdf());
    assert!(all.values().any(|(text, _)| text.contains("/K1x19999") && text.contains("/K2x0 ") && text.contains("/K2x19999")));
    // 2000 merges of 40000 entries take minutes.
    assert!(began.elapsed().as_secs() < 60, "{:?}", began.elapsed());
}

/// Helvetica Neue's ligatures by their glyphs, in a job; skipped, and
/// said so, without that font of macOS.
#[test]
fn helvetica_neue_ligatures_if_installed() {
    let path = "/System/Library/Fonts/HelveticaNeue.ttc";
    let Ok(font) = std::fs::read(path) else {
        return crate::ntpf_tests::skipped("helvetica_neue_ligatures_if_installed", &format!("the font Helvetica Neue is not there ({path})"));
    };
    let face = ttf_parser::Face::parse(&font, 0).unwrap();
    let codes = ['A', '\u{FB01}', '\u{FB00}', '\u{FB03}', '\u{FB04}'];
    let glyphs = codes.map(|code| face.glyph_index(code).unwrap().0);
    let mut job = job(5, b"", None);
    job.blob(1, &font);
    send_native(&mut job);
    let mut marks = Marks::default();
    for (index, &glyph) in glyphs.iter().enumerate() {
        marks.native(index as i32 * 20 * PT, 50 * PT, 7, &[(glyph, 0)]);
    }
    page(&mut job, 0, &marks, false);
    job.render(0, 0, 1);
    let all = objects(&job.pdf());
    let (_, cmap) = all.values().find(|(_, data)| data.contains("beginbfchar")).unwrap();
    for (glyph, code) in glyphs.iter().zip(codes) {
        assert!(cmap.contains(&format!("<{glyph:04X}> <{:04X}>", code as u32)), "{code}: {cmap}");
    }
}

/// A native font's glyphs past its last one, once with an earlier job's
/// font still kept.
#[test]
#[ignore = "needs TeX Live"]
fn native_glyphs_that_are_not_drawn_are_named() {
    let mut job = job(7, b"", None);
    job.blob(1, &tex_file("lmroman10-regular.otf").unwrap());
    send_native(&mut job);
    let count = 821;
    let mut marks = Marks::default();
    for glyph in [27, 60_000, count - 1, count + 100, 60_000] {
        marks.native(0, 10 * PT, 7, &[(glyph, 0)]);
    }
    page(&mut job, 0, &marks, false);
    job.render(0, 0, 1);
    let mut server = crate::server::Server::new();
    for _ in 0..2 {
        let name = "lmroman10-regular.otf 0".to_owned();
        assert_eq!(crate::ntpf16_tests::undrawn(&mut server, &job), (vec![(name.clone(), 60_000, 2), (name, 921, 2)], 2));
    }
}

/// Characters in forms: where a page shows the form first, or at the end.
#[test]
fn characters_of_forms_that_are_not_drawn() {
    let program = crate::ntpf16_tests::made_up_file();
    let glyphs = |codes: &[u8]| {
        let mut marks = Marks::default();
        for &code in codes {
            marks.glyph(0, 10 * PT, 1, code);
        }
        marks
    };
    let mut job = job(7, b"", None);
    job.blob(9, &program).font(1, &crate::ntpf16_tests::plain_font(5 * PT), &[0, 1]);
    job.type1(1, 9, None, Some("made"), false, b"\0\0");
    // Form 1 is shown on page 1, 2 by no page but at once written, 3 nowhere.
    send_form(&mut job, 1, &FormObject::default(), &glyphs(b"AFG"));
    send_form(&mut job, 2, &FormObject { index: 2, immediate: true, ..FormObject::default() }, &glyphs(b"GH"));
    send_form(&mut job, 3, &FormObject { index: 3, ..FormObject::default() }, &glyphs(b"X"));
    page(&mut job, 0, &glyphs(b"AG"), false);
    page(&mut job, 1, &show(0, 20, 1), false);
    let named = |list: &[u32]| (list.iter().map(|&code| ("1".to_owned(), code, 1)).collect::<Vec<_>>(), list.len() as u32);
    for (range, want) in [((0, 2), named(&[71, 70, 72])), ((1, 2), named(&[70, 71, 72])), ((0, 1), named(&[71, 72]))] {
        job.render(0, range.0, range.1);
        assert_eq!(crate::ntpf16_tests::undrawn(&mut crate::server::Server::new(), &job), want, "{range:?}");
        job.messages.pop();
        // pdfTeX mode.
        let at = job.messages.iter().position(|(kind, _)| *kind == wire::SETTINGS).unwrap();
        job.messages[at].1[0] = 0;
        job.render(0, range.0, range.1);
        assert_eq!(crate::ntpf16_tests::undrawn(&mut crate::server::Server::new(), &job), want, "pdfTeX mode {range:?}");
        job.messages.pop();
        job.messages[at].1[0] = 1;
    }
}
