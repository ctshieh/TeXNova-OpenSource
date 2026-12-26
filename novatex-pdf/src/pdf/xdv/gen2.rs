// SPDX-License-Identifier: GPL-2.0-or-later
//
// Written in Rust; what it reads or writes follows these files:
//   dvipdfmx, dvi.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 2012-2015 by Khaled Hosny <khaledhosny@eglug.org>
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-26.
//! Gen-2 pages to the XeTeX backend: marks become the operations the XDV
//! would carry (dvi::write writes the same positions), so the PDF is the
//! one xdvipdfmx makes from that XDV.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use super::agl::GlyphList;
use super::doc::{Form, Forms, Interp, MapRecord, NativeFace, Op, TfmFace, A4};
use crate::expand::pdf::PdfObject;
use crate::expand::PdfSettings;
use crate::layout::{AnnotationKind, BoxSpan, Mark, Page, PdfAction, PdfWhatsit};
use crate::pdf::{PdfError, Type1Font};


static GLYPH_LISTS: OnceLock<RwLock<Arc<GlyphList>>> = OnceLock::new();

fn lists() -> &'static RwLock<Arc<GlyphList>> {
    GLYPH_LISTS.get_or_init(|| RwLock::new(Arc::new(GlyphList::new(&[]))))
}

/// Sets the Adobe glyph lists xdvipdfmx reads for ToUnicode CMaps from
/// glyph names: the texts of texglyphlist.txt, pdfglyphlist.txt and
/// glyphlist.txt, in that order.
pub fn set_glyph_lists(texts: &[&str]) {
    if let Ok(mut slot) = lists().write() {
        *slot = Arc::new(GlyphList::new(texts));
    }
}

pub(crate) fn glyph_list() -> Arc<GlyphList> {
    lists().read().map(|list| list.clone()).unwrap_or_else(|_| Arc::new(GlyphList::new(&[])))
}

/// Interprets every page (fonts and colors are the whole job's) and
/// writes pages `range`.
pub(crate) fn write(
    pages: &[Page<'_>],
    range: std::ops::Range<usize>,
    fonts: &[Type1Font<'_>],
    document: &crate::pdf::Document,
) -> Result<Vec<u8>, PdfError> {
    // Before NTPF 1.6 the record only restated the color stacks.
    let page_start = !document.xetex_page_attr;
    let mut page_attrs = Vec::new();
    if document.xetex_page_attr {
        for (index, page) in range.clone().zip(&pages[range.clone()]) {
            let source = page.pdf.as_ref().map_or(&[][..], |pdf| &pdf.page_attr);
            let attr = super::pageattr::PageAttr::parse(source, document.settings.objects.len());
            page_attrs.push(attr.map_err(|what| PdfError::Protocol(format!("page {index}: pageattr: {what}")))?);
        }
    }
    // NTPF 1.7: the last page only holds the job's forms.
    let (pages, forms) = match pages.split_last() {
        Some((last, pages)) if document.form_page => (pages, last.marks()),
        _ => (pages, &[][..]),
    };
    let job = document.xetex_forms.then_some(&document.settings);
    let mut interp = interpret(pages, forms, fonts, Some(&document.settings), job, page_start)?;
    if let Some(error) = interp.error.take() {
        return Err(PdfError::Protocol(error));
    }
    if job.is_some() {
        named_objects(&mut interp, &pages[range.clone()], range.clone(), document);
    }
    // The job's objects, links, destinations, outlines and images, as the
    // pdfTeX-mode writer writes them.
    let prelude = crate::pdf::xetex_records(pages, &interp, range.clone(), document)?;
    let mut pdf = super::doc::write_document(&mut interp, &glyph_list(), range.clone(), Some(&document.settings.clock), prelude.as_ref(), &page_attrs)
        .map_err(|(font, reason)| PdfError::NativeFontFile { font, reason })?;
    // NTPF 1.8: the whole job's first page says the version. Only the
    // header follows it.
    if document.xetex_version {
        let specials = pages.first().into_iter().flat_map(|page| page.marks()).filter_map(|mark| match mark {
            Mark::Special { text, .. } => Some(&text[..]),
            _ => None,
        });
        if let Some((major, minor)) = super::specials::pdf_version(specials).filter(|_| pdf.starts_with(super::obj::HEADER)) {
            pdf[5] = b'0' + major;
            pdf[7] = b'0' + minor;
        }
    }
    let own = forms.iter().filter_map(|mark| match mark {
        Mark::Form { object, marks, .. } => Some((*object, marks.as_slice())),
        _ => None,
    });
    let written = forms.iter().filter(|mark| matches!(mark, Mark::Form { object, .. } if interp.written_forms.contains(object)));
    crate::undrawn::find(pages[range].iter().map(|page| page.marks()), &own.collect(), written);
    Ok(pdf)
}

/// The pages as the XDV xetex writes them reads in xdvipdfmx: positions
/// after a character are where its set_char leaves them by the TFM's
/// fix_word width (sqxfw), which can be a scaled point from TeX's own,
/// until the pop that ends its box.
fn interpret(
    pages: &[Page<'_>],
    form_marks: &[Mark<'_>],
    fonts: &[Type1Font<'_>],
    settings: Option<&PdfSettings>,
    job: Option<&Arc<PdfSettings>>,
    page_start: bool,
) -> Result<Interp, PdfError> {
    let mut tfm: Vec<TfmFace> = Vec::new();
    let mut tfm_index: HashMap<usize, usize> = HashMap::new();
    for resource in fonts {
        let font = resource.font;
        let mut widths = [0i32; 256];
        for (code, width) in widths.iter_mut().enumerate() {
            *width = font.fix_width(code as u8);
        }
        let encoding = resource
            .map_encoding
            .then(|| Arc::new(resource.names.iter().map(|name| name.map(str::to_owned)).collect::<Vec<_>>()));
        // xdvipdfmx shares a font among the sizes of one TFM.
        let ident = match (resource.tfm, resource.map_encoding) {
            (Some(tfm), _) => tfm.to_owned(),
            (None, false) => resource.name.to_owned(),
            (None, true) => format!("{}/{}", resource.name, resource.encoding_name.unwrap_or("")),
        };
        tfm_index.insert(crate::pdf::font_address(font), tfm.len());
        tfm.push(TfmFace {
            key: crate::pdf::font_address(font),
            name: ident,
            size: font.size(),
            fix_widths: Arc::new(widths),
            bitmap: resource.bitmap.clone(),
            map: resource.bitmap.is_none().then(|| MapRecord {
                pfb: Arc::from(resource.pfb),
                encoding,
                enc_name: resource.encoding_name.unwrap_or("Encoding").to_owned(),
                extend: 1.0,
                slant: 0.0,
            }),
        });
    }
    let mut native: Vec<NativeFace> = Vec::new();
    let mut native_index: HashMap<usize, usize> = HashMap::new();
    let mut interp = Interp::new(NUM, DEN, 1000, A4);
    // pdfTeX's color stacks, carried from page to page.
    let mut stacks = settings.map(crate::pdf::ColorStacks::new);
    interp.specials.job = job.cloned();
    // The forms' operations first; each form's color stacks start as the
    // job's do.
    let mut forms = Forms::new();
    for mark in form_marks {
        let Mark::Form { object, marks, .. } = mark else { continue };
        let Some(PdfObject::Form { attr, resources, index, size, .. }) = settings.and_then(|settings| settings.object(*object)) else { continue };
        let mut stacks = settings.map(crate::pdf::ColorStacks::new);
        let ops = collect(marks, None, &tfm, &tfm_index, &mut native, &mut native_index, settings, stacks.as_mut(), false)?;
        forms.insert(*object, Form { ops, index: *index, size: *size, attr, resources });
    }
    for page in pages {
        let page_start = page_start && page.pdf.is_some();
        let ops = collect(page.marks(), Some(&page.boxes), &tfm, &tfm_index, &mut native, &mut native_index, settings, stacks.as_mut(), page_start)?;
        interp.page(&ops, &tfm, &native, &forms);
    }
    // Forms no page shows, for what names them.
    for &object in forms.keys() {
        interp.form(object, &tfm, &native, &forms);
    }
    Ok(interp)
}

/// TeX's DVI units (dvi::write's num and den).
const NUM: u32 = 25_400_000;
const DEN: u32 = 473_628_672;

/// NTPF 1.7: the forms and images to write: those the pages show, those
/// the job wants written, and those an object, special or record names, on
/// the pages or in another of them.
fn named_objects(interp: &mut Interp, pages: &[Page<'_>], range: std::ops::Range<usize>, document: &crate::pdf::Document) {
    use super::specials::{object_references, references};
    let settings = &document.settings;
    let mut found: Vec<usize> = document.immediate_forms.iter().map(|&object| object as usize).collect();
    let mut name = |number: usize| found.push(number);
    let action = |action: &PdfAction, name: &mut dyn FnMut(usize)| match action {
        PdfAction::User(text) | PdfAction::Page { text, .. } => references(text, name),
        PdfAction::Goto { .. } | PdfAction::Thread { .. } => {}
    };
    for object in &settings.objects {
        match object {
            PdfObject::Raw { data, stream, attr } => {
                references(attr, &mut name);
                references(data.as_deref().filter(|_| !stream).unwrap_or(&[]), &mut name);
            }
            PdfObject::Image { attr, .. } => references(attr, &mut name),
            PdfObject::Direct(text) => references(text, &mut name),
            PdfObject::Outline(outline) => references(&outline.attr, &mut name),
            PdfObject::Action(of) => action(of, &mut name),
            _ => {}
        }
    }
    for text in [&settings.catalog, &settings.names, &settings.info, &document.pages_attr] {
        references(text, &mut name);
    }
    for page in pages {
        references(page.pdf.as_ref().map_or(&[][..], |pdf| &pdf.page_attr), &mut name);
        for mark in page.marks() {
            let Mark::Annotation(annotation) = mark else { continue };
            match &annotation.kind {
                AnnotationKind::Annot(text) => references(text, &mut name),
                AnnotationKind::Link { attr, action: of } => {
                    references(attr, &mut name);
                    action(of, &mut name);
                }
            }
        }
    }
    interp.specials.objects.iter().for_each(|value| object_references(value, &mut name));
    for form in interp.special_forms.values() {
        form.shown.forms.iter().for_each(|&object| name(object as usize));
        form.shown.resources.0.iter().for_each(|(_, value)| object_references(value, &mut name));
    }
    for page in &interp.pages[range] {
        page.shown.forms.iter().for_each(|&object| name(object as usize));
        page.shown.resources.0.iter().for_each(|(_, value)| object_references(value, &mut name));
    }
    let mut seen = std::collections::BTreeSet::new();
    while let Some(number) = found.pop() {
        let number = i32::try_from(number).unwrap_or(0);
        if !matches!(settings.object(number), Some(PdfObject::Form { .. } | PdfObject::Image { .. })) || !seen.insert(number) {
            continue;
        }
        let Some(form) = interp.forms.get(&number) else { continue };
        found.extend(form.shown.forms.iter().chain(&form.shown.images).map(|&object| object as usize));
        for (_, value) in form.dict.0.iter().chain(&form.shown.resources.0) {
            object_references(value, &mut |number| found.push(number));
        }
    }
    let (forms, images) = seen.into_iter().partition(|number| interp.forms.contains_key(number));
    interp.written_forms = forms;
    interp.written_images = images;
}

/// A page's operations; or a form's, without box records: its characters
/// go where the engine put them.
#[allow(clippy::too_many_arguments)]
fn collect<'m>(
    marks: &'m [Mark<'_>],
    boxes: Option<&[BoxSpan]>,
    tfm: &[TfmFace],
    tfm_index: &HashMap<usize, usize>,
    native: &mut Vec<NativeFace>,
    native_index: &mut HashMap<usize, usize>,
    settings: Option<&crate::expand::PdfSettings>,
    mut stacks: Option<&mut crate::pdf::ColorStacks>,
    page_start: bool,
) -> Result<Vec<Op<'m>>, PdfError> {
    use crate::native_font::d2fix;
    // hlist_out and vlist_out push and pop every box inside the page.
    let mut spans: Vec<std::ops::Range<u32>> = boxes.unwrap_or(&[]).iter().map(|span| span.marks.clone()).collect();
    spans.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut next_span = 0;
    let mut stack: Vec<(u32, i32)> = Vec::new();
    let mut drift = 0i32;
    let mut ops = Vec::with_capacity(marks.len());
    // pdf_out_colorstack_startpage, at the page's origin (a PDF page's).
    if let Some(stacks) = stacks.as_deref().filter(|_| page_start) {
        for (text, mode) in stacks.page_start() {
            ops.push(Op::Literal { at: None, mode, text });
        }
    }
    for (index, mark) in marks.iter().enumerate() {
        let index = index as u32;
        while let Some(&(end, saved)) = stack.last() {
            if end > index {
                break;
            }
            drift = saved;
            stack.pop();
        }
        while next_span < spans.len() && spans[next_span].start <= index {
            if spans[next_span].end > index {
                stack.push((spans[next_span].end, drift));
            }
            next_span += 1;
        }
        match mark {
            &Mark::Glyph { h, v, glyph } => {
                let Some(&font) = tfm_index.get(&crate::pdf::font_address(glyph.font)) else {
                    return Err(PdfError::MissingFont);
                };
                ops.push(Op::Char { h: h.saturating_add(drift), v, font, code: glyph.code });
                if boxes.is_none() {
                    continue;
                }
                let set = super::dev::sqxfw(tfm[font].size, tfm[font].fix_widths[usize::from(glyph.code)]);
                drift = drift.saturating_add(set.saturating_sub(glyph.font.glyph(glyph.code).map_or(0, |metrics| metrics.width)));
            }
            &Mark::Rule { h, v, width, height, .. } => ops.push(Op::Rule { h: h.saturating_add(drift), v, width, height }),
            Mark::Special { h, v, text } => ops.push(Op::Special { h: h.saturating_add(drift), v: *v, text }),
            Mark::NativeGlyphs { h, v, word } => {
                let font = match native_index.get(&word.font) {
                    Some(&font) => font,
                    None => {
                        let engine = &word.engine;
                        native.push(NativeFace {
                            path: String::from_utf8_lossy(&engine.file_name).into_owned(),
                            index: engine.face_index,
                            data: engine.program.loaded(),
                            size: d2fix(f64::from(engine.point_size)),
                            vertical: engine.vertical,
                            rgba: engine.colored.then_some(engine.rgb),
                            extend: if engine.extend != 1.0 { d2fix(f64::from(engine.extend)) } else { 0x10000 },
                            slant: if engine.slant != 0.0 { d2fix(f64::from(engine.slant)) } else { 0 },
                            embolden: if engine.embolden != 0.0 { d2fix(f64::from(engine.embolden)) } else { 0 },
                        });
                        native_index.insert(word.font, native.len() - 1);
                        native.len() - 1
                    }
                };
                let glyphs = word.glyphs.iter().map(|glyph| (glyph.x, glyph.y, glyph.id)).collect();
                ops.push(Op::Glyphs { h: h.saturating_add(drift), v: *v, font, glyphs, text: word.text.clone() });
            }
            // Placed as the pdfTeX-mode writer places it; the page's origin
            // is TeX's (0, 0), y upwards.
            &Mark::Image { h, v, object, width, height } => {
                if let Some(text) = settings.and_then(|settings| crate::pdf::image_placement(settings, object, width, height, i64::from(h.saturating_add(drift)), -i64::from(v), true)) {
                    ops.push(Op::Image { object, text });
                }
            }
            // Written before the pages (crate::pdf::xetex_records).
            Mark::Annotation(_) | Mark::Destination(_) => {}
            // NTPF's tag 4, as the pdfTeX-mode writer writes it.
            Mark::Pdf { h, v, whatsit } => {
                let at = Some((h.saturating_add(drift), *v));
                match whatsit {
                    PdfWhatsit::Literal { mode, text } => ops.push(Op::Literal { at, mode: *mode, text: text.to_vec() }),
                    PdfWhatsit::ColorStack { stack, command, text } => {
                        if let Some((text, mode)) = stacks.as_deref_mut().and_then(|stacks| stacks.apply(*stack, *command, text)) {
                            ops.push(Op::Literal { at, mode, text });
                        }
                    }
                    PdfWhatsit::SetMatrix(text) => {
                        let m = crate::pdf::set_matrix(text)?;
                        ops.push(Op::Transform { h: h.saturating_add(drift), v: *v, m });
                    }
                    PdfWhatsit::Save => ops.push(Op::Save),
                    PdfWhatsit::Restore => ops.push(Op::Restore),
                    PdfWhatsit::InterwordSpace(_) | PdfWhatsit::FakeSpace | PdfWhatsit::Other => {}
                }
            }
            // pdfTeX's other whatsits have no XDV form.
            Mark::SavePos { .. } | Mark::Missing(_) => {}
            // NTPF 1.7; no form is known before.
            Mark::Form { h, v, object, .. } => ops.push(Op::Form { h: h.saturating_add(drift), v: *v, object: *object }),
        }
    }
    Ok(ops)
}
