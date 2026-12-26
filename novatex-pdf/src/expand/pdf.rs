// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   pdfTeX, pdftex.web:
//     Copyright 1996-2026 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, utils.c:
//     Copyright 1996-2017 Han The Thanh, <thanh@pdftex.org>
// Changed by TeXNova between 2026-12-16 and 2026-12-24.
//! The document-level PDF state the writer reads, as the backend decodes
//! it from an NTPF job: the object table, outlines, color stacks and the
//! catalog texts (pdfTeX's obj_tab and its pdf_* document variables).

use std::sync::Arc;

use crate::layout::{DestId, PdfAction, DIRECT_ALWAYS};

#[derive(Clone, Debug)]
pub(crate) struct ColorStackInit {
    pub(crate) init: Vec<u8>,
    pub(crate) literal_mode: u8,
    pub(crate) page_start: bool,
}

/// An entry of the object table: every object number the job handed out.
#[derive(Clone, Debug)]
pub(crate) enum PdfObject {
    /// \pdfobj; `data` is None while reserved.
    Raw { data: Option<Vec<u8>>, stream: bool, attr: Vec<u8> },
    /// An annotation's number, written when its whatsit ships.
    Annot,
    /// \pdfximage: the image and its scaled size; `index` is the n of /Im.
    Image { image: Arc<crate::pdf::image::Image>, attr: Vec<u8>, index: i32, size: [i32; 3] },
    /// \pdfxform; `index` is the n of /Fm.
    Form { attr: Vec<u8>, resources: Vec<u8>, index: i32, size: [i32; 3] },
    /// An object written as it is, as an outline's action and title.
    Direct(Vec<u8>),
    /// NTPF 1.3: an outline's or the open action's action, written as a
    /// link's.
    Action(crate::layout::PdfAction),
    /// NTPF 1.3: an outline's title, written as a PDF string.
    Title(Vec<u8>),
    Outline(Outline),
    Page(i32),
    Dest(DestId),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Outline {
    pub(crate) action: i32,
    pub(crate) title: i32,
    pub(crate) count: i32,
    pub(crate) attr: Vec<u8>,
    pub(crate) prev: i32,
    pub(crate) next: i32,
    pub(crate) first: i32,
    pub(crate) last: i32,
    pub(crate) parent: i32,
}

pub(crate) const COLOR_DEFAULT: &[u8] = b"0 g 0 G";

/// The default stack 0 as pdfTeX makes it.
pub(crate) fn default_color_stack() -> ColorStackInit {
    ColorStackInit { init: COLOR_DEFAULT.to_vec(), literal_mode: DIRECT_ALWAYS, page_start: true }
}

/// What write_action needs a number for: a page, or a destination.
pub(crate) enum ObjectKey<'k> {
    Page(i32),
    Dest(&'k DestId),
}

/// pdf_print_str: a string printed as a PDF string; one already in
/// parentheses, or a valid even-length hex string, is printed as it is.
pub(crate) fn pdf_string(text: &[u8], out: &mut Vec<u8>) {
    if text.is_empty() {
        out.extend_from_slice(b"()");
        return;
    }
    if text[0] == b'(' && text[text.len() - 1] == b')' {
        out.extend_from_slice(text);
        return;
    }
    let hex = text.len() % 2 == 0
        && text[0] == b'<'
        && text[text.len() - 1] == b'>'
        && text[1..text.len() - 1].iter().all(u8::is_ascii_hexdigit);
    if hex {
        out.extend_from_slice(text);
    } else {
        out.push(b'(');
        out.extend_from_slice(text);
        out.push(b')');
    }
}

/// write_action (pdftex.web): an action dictionary, or a user action's
/// text, followed by a newline.
pub(crate) fn write_action(action: &PdfAction, out: &mut Vec<u8>, object: &mut dyn FnMut(ObjectKey<'_>) -> i32) {
    let file = match action {
        PdfAction::User(text) => {
            out.extend_from_slice(text);
            out.push(b'\n');
            return;
        }
        PdfAction::Goto { file, .. } | PdfAction::Page { file, .. } | PdfAction::Thread { file, .. } => file,
    };
    out.extend_from_slice(b"<< ");
    if let Some(file) = file {
        out.extend_from_slice(b"/F ");
        pdf_string(file, out);
        out.push(b' ');
        let new_window = match action {
            PdfAction::Goto { new_window, .. } | PdfAction::Page { new_window, .. } => *new_window,
            _ => 0,
        };
        if new_window > 0 {
            out.extend_from_slice(if new_window == 1 { b"/NewWindow true " } else { b"/NewWindow false " });
        }
    }
    match action {
        PdfAction::Page { file, page, text, .. } => {
            match file {
                None => {
                    let number = object(ObjectKey::Page(*page));
                    out.extend_from_slice(format!("/S /GoTo /D [{number} 0 R").as_bytes());
                }
                Some(_) => out.extend_from_slice(format!("/S /GoToR /D [{}", page - 1).as_bytes()),
            }
            out.push(b' ');
            out.extend_from_slice(text);
            out.push(b']');
        }
        PdfAction::Goto { file, id, .. } => {
            let number = match file {
                None => {
                    out.extend_from_slice(b"/S /GoTo ");
                    Some(object(ObjectKey::Dest(id)))
                }
                Some(_) => {
                    out.extend_from_slice(b"/S /GoToR ");
                    None
                }
            };
            match (id, number) {
                (DestId::Name(name), _) => {
                    out.extend_from_slice(b"/D ");
                    pdf_string(name, out);
                }
                (DestId::Num(_), Some(number)) => out.extend_from_slice(format!("/D {number} 0 R").as_bytes()),
                (DestId::Num(_), None) => {}
            }
        }
        PdfAction::Thread { file, id } => {
            out.extend_from_slice(b"/S /Thread ");
            match id {
                DestId::Name(name) => {
                    out.extend_from_slice(b"/D ");
                    pdf_string(name, out);
                }
                DestId::Num(number) if file.is_some() => out.extend_from_slice(format!("/D {number}").as_bytes()),
                // Threads are not ported: a thread by number has no object.
                DestId::Num(number) => out.extend_from_slice(format!("/D {number}").as_bytes()),
            }
        }
        PdfAction::User(_) => unreachable!(),
    }
    out.extend_from_slice(b" >>\n");
}

/// ext_xn_over_d (utils.c): x·n/d in floating point, rounded.
pub(crate) fn ext_xn_over_d(x: i32, n: i32, d: i32) -> i32 {
    let mut r = f64::from(x) * f64::from(n) / f64::from(d);
    if r > f64::EPSILON {
        r += 0.5;
    } else {
        r -= 0.5;
    }
    r as i32
}
