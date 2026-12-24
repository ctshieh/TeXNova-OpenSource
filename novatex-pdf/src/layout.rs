// SPDX-License-Identifier: GPL-2.0-or-later
//! The backend's page model: what an NTPF page decodes to. Positions are
//! TeX scaled points from the page's top left corner, v growing downward,
//! as a DVI page's h and v.

use std::sync::Arc;

use crate::font::Font;

/// The engine's source positions do not cross the process boundary; the
/// writer only carries this placeholder.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct SourceTag;

impl SourceTag {
    pub const NONE: Self = SourceTag;
}

#[derive(Clone, Copy, Debug)]
pub struct Glyph<'a> {
    pub font: &'a Font,
    pub code: u8,
    pub source: SourceTag,
}

impl PartialEq for Glyph<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.font, other.font) && self.code == other.code
    }
}

#[derive(Clone, Debug)]
pub struct Page<'a> {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) marks: Arc<Vec<Mark<'a>>>,
    /// The PDF page parameters; None for a page shipped in DVI mode.
    pub(crate) pdf: Option<PdfPage>,
    /// Each shipped box's range of marks (DVI push … pop).
    pub(crate) boxes: Arc<Vec<BoxSpan>>,
}

impl<'a> Page<'a> {
    pub fn marks(&self) -> &[Mark<'a>] {
        self.marks.as_slice()
    }
}

#[derive(Clone, Debug)]
pub struct BoxSpan {
    pub marks: std::ops::Range<u32>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PdfPage {
    pub page_width: i32,
    pub page_height: i32,
    pub h_origin: i32,
    pub v_origin: i32,
    pub page_attr: Vec<u8>,
    pub page_resources: Vec<u8>,
}

/// \pdfliteral modes.
pub const SET_ORIGIN: u8 = 0;
pub const DIRECT_PAGE: u8 = 1;
pub const DIRECT_ALWAYS: u8 = 2;

/// \pdfcolorstack commands.
pub const COLORSTACK_SET: u8 = 0;
pub const COLORSTACK_PUSH: u8 = 1;
pub const COLORSTACK_POP: u8 = 2;
pub const COLORSTACK_CURRENT: u8 = 3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PdfWhatsit {
    Literal { mode: u8, text: Arc<[u8]> },
    ColorStack { stack: i32, command: u8, text: Arc<[u8]> },
    SetMatrix(Arc<[u8]>),
    Save,
    Restore,
    /// NTPF 1.7: \pdfinterwordspaceon and \pdfinterwordspaceoff.
    InterwordSpace(bool),
    /// NTPF 1.7: \pdffakespace.
    FakeSpace,
    /// A whatsit the page format carries but the writer does not act on.
    Other,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PdfAction {
    User(Arc<[u8]>),
    Goto { file: Option<Arc<[u8]>>, id: DestId, new_window: u8 },
    Page { file: Option<Arc<[u8]>>, page: i32, text: Arc<[u8]>, new_window: u8 },
    Thread { file: Option<Arc<[u8]>>, id: DestId },
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum DestId {
    Num(i32),
    Name(Arc<[u8]>),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DestKind {
    Xyz(Option<i32>),
    Fit,
    FitH,
    FitV,
    FitB,
    FitBH,
    FitBV,
    FitR,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Annotation {
    /// The object number, None for a link's continuation on a later line,
    /// which gets a new object.
    pub object: Option<i32>,
    pub rect: [i32; 4],
    pub kind: AnnotationKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AnnotationKind {
    Annot(Arc<[u8]>),
    Link { attr: Arc<[u8]>, action: Arc<PdfAction> },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Destination {
    pub id: DestId,
    pub kind: DestKind,
    pub h: i32,
    pub v: i32,
    pub rect: [i32; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeGlyph {
    pub id: u16,
    pub cluster: u16,
    pub x: i32,
    pub y: i32,
}

/// A run of glyphs in an OpenType font (XDV's native glyph array).
#[derive(Clone, Debug)]
pub struct NativeWord {
    /// The font's key in the job (fixed per font, not the engine's number).
    pub font: usize,
    pub(crate) engine: Arc<crate::native_font::NativeFont>,
    pub glyphs: Box<[NativeGlyph]>,
    /// NTPF 1.7: the text the glyphs stand for, in UTF-16; none if empty.
    pub(crate) text: Box<[u16]>,
}

impl PartialEq for NativeWord {
    fn eq(&self, other: &Self) -> bool {
        self.font == other.font && self.glyphs == other.glyphs && self.text == other.text
    }
}

/// A character that a virtual font asks for and no font has.
#[derive(Clone, Copy, Debug)]
pub struct Missing<'a> {
    pub(crate) font: &'a Font,
    pub(crate) code: u32,
    pub(crate) reason: crate::undrawn::Reason,
}

impl PartialEq for Missing<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.font, other.font) && (self.code, self.reason) == (other.code, other.reason)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark<'a> {
    Glyph { h: i32, v: i32, glyph: Glyph<'a> },
    Rule { h: i32, v: i32, width: i32, height: i32, source: SourceTag },
    Special { h: i32, v: i32, text: Arc<[u8]> },
    Pdf { h: i32, v: i32, whatsit: PdfWhatsit },
    /// An image's lower left corner and size.
    Image { h: i32, v: i32, object: i32, width: i32, height: i32 },
    /// What a virtual font asks for and no font has: nothing is drawn.
    Missing(Missing<'a>),
    /// A form's lower left corner, and its content's marks.
    Form { h: i32, v: i32, object: i32, marks: Arc<Vec<Mark<'a>>> },
    Annotation(Arc<Annotation>),
    Destination(Arc<Destination>),
    SavePos { h: i32, v: i32 },
    NativeGlyphs { h: i32, v: i32, word: Arc<NativeWord> },
}
