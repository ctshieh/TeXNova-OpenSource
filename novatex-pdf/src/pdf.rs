// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   pdfTeX, pdftex.web:
//     Copyright 1996-2026 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, writefont.c:
//     Copyright 1996-2021 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, writet1.c:
//     Copyright 1996-2023 Han The Thanh <thanh@pdftex.org>
//   pdfTeX, writet3.c:
//     Copyright 1996-2019 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, utils.c:
//     Copyright 1996-2017 Han The Thanh, <thanh@pdftex.org>
// Changed by TeXNova between 2026-12-16 and 2026-12-26.
//! Native PDF export from the same positioned marks used by the resident core.

pub(crate) mod epdf_font;
pub(crate) mod image;
pub(crate) mod inflate;
mod crypt;
pub(crate) mod bitmap;
mod deflate;
pub(crate) mod packed;
pub(crate) mod reader;
pub(crate) mod subset;
mod type1;
pub(crate) mod xdv;

pub use xdv::gen2::set_glyph_lists;

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::io::Write as _;
use std::sync::{Arc, Mutex};

use crate::expand::pdf::{ext_xn_over_d, ObjectKey, PdfObject};
use crate::expand::PdfSettings;
use crate::font::Font;
use crate::layout::{
    AnnotationKind, DestId, DestKind, Mark, Page, PdfAction, PdfWhatsit, COLORSTACK_CURRENT, COLORSTACK_POP, COLORSTACK_PUSH, COLORSTACK_SET,
    DIRECT_ALWAYS, DIRECT_PAGE, SET_ORIGIN,
};
use crate::scaled::{dimension, Unit};
use crate::undrawn::{self, Reason};

pub(crate) use type1::regular_program;
pub use type1::{FontResourceError, GlyphUnicode, Type1Font, Type1Program};

const ONE_BP: i32 = 65_782;
const ONE_HUNDRED_BP: i64 = 6_578_176;
/// pdfTeX's min_bp_val at three decimal digits: one_hundred_bp / 10^5.
const MIN_BP_VAL: i64 = (ONE_HUNDRED_BP + 50_000) / 100_000;

/// Page dimensions and origin in TeX scaled points.
///
/// A zero width or height follows pdfTeX's `\pdfpagewidth=0` and
/// `\pdfpageheight=0`: that side of each page is the shipped box's extent
/// plus the origin on both sides.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Paper {
    pub width: i32,
    pub height: i32,
    pub horizontal_origin: i32,
    pub vertical_origin: i32,
}

impl Paper {
    pub fn a4() -> Self {
        // TeX Live's pdftexconfig.tex specifies 1 true in.
        let origin = dimension(false, 1, b"", Unit::In, Some(1000)).unwrap();
        Self {
            width: dimension(false, 210, b"", Unit::Mm, None).unwrap(),
            height: dimension(false, 297, b"", Unit::Mm, None).unwrap(),
            horizontal_origin: origin,
            vertical_origin: origin,
        }
    }

    /// pdfTeX's INITEX default: `\pdfpagewidth` and `\pdfpageheight` are
    /// zero, so every page is sized from its shipped box, and the origins
    /// are pdftex.web's `one_true_inch`, `(7227 * 65536 + 50) div 100`.
    /// That rounds 72.27pt to 4736287sp, one more than scanning `1 true in`
    /// gives, which is what pdftexconfig.tex sets for formats.
    pub fn shipped_box() -> Self {
        const ONE_TRUE_INCH: i32 = (7227 * 65536 + 50) / 100;
        Self {
            width: 0,
            height: 0,
            horizontal_origin: ONE_TRUE_INCH,
            vertical_origin: ONE_TRUE_INCH,
        }
    }

    fn derives_size(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The paper for one page; a zero side becomes `extent + 2 * origin`.
    fn for_page(self, page: &Page<'_>) -> Result<Self, PdfError> {
        let side = |given: i32, extent: i32, origin: i32| {
            if given != 0 {
                return Ok(given);
            }
            let size = i64::from(extent) + 2 * i64::from(origin);
            i32::try_from(size)
                .ok()
                .filter(|size| *size > 0)
                .ok_or(PdfError::InvalidPaperSize)
        };
        Ok(Self {
            width: side(self.width, page.width, self.horizontal_origin)?,
            height: side(self.height, page.height, self.vertical_origin)?,
            ..self
        })
    }
}

#[derive(Debug)]
pub enum PdfError {
    InvalidPaperSize,
    MissingFont,
    /// NTPF 1.3: \pdfgentounicode for a font with neither a program nor
    /// an encoding file, whose glyph names are unknown.
    GlyphNamesUnknown(String),
    InvalidFontSize,
    MissingCharacter { font: String, code: u8 },
    DuplicateFont,
    SizeLimit,
    /// A page shipped while \pdfoutput was not positive.
    DviPage,
    /// pdf_out_setmatrix: "\pdfsetmatrix: Unrecognized format."
    SetMatrixFormat,
    /// An image that cannot be written, with pdfTeX's message.
    Image(String),
    /// A virtual font's packet could not be set.
    VirtualFont(crate::vf::VfError),
    /// XeTeX native-font glyphs, which the writer cannot embed yet.
    NativeFont,
    /// A native font whose program xdvipdfmx's writer cannot embed, with
    /// the reason: a variable font with CFF2 outlines, or one it cannot read.
    NativeFontFile { font: String, reason: &'static str },
    /// Records that do not fit together, such as an outline tree with a
    /// cycle or a link to an outline that was never sent.
    Protocol(String),
}

impl fmt::Display for PdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPaperSize => f.write_str("invalid PDF page dimensions"),
            Self::Protocol(message) => f.write_str(message),
            Self::InvalidFontSize => f.write_str("font size rounds to zero in PDF units"),
            Self::MissingFont => {
                f.write_str("the PDF font resource for a laid-out glyph is missing")
            }
            Self::GlyphNamesUnknown(font) => write!(f, "{font}: no font program and no encoding file to name its glyphs"),
            Self::MissingCharacter { font, code } => {
                write!(f, "{font} has no PDF glyph for slot {code}")
            }
            Self::DuplicateFont => f.write_str("duplicate PDF resource for a TFM font"),
            Self::SizeLimit => f.write_str("PDF object or file size exceeded classic xref limits"),
            Self::DviPage => f.write_str("a page was shipped out in DVI mode"),
            Self::SetMatrixFormat => f.write_str("pdfTeX error (\\pdfsetmatrix): Unrecognized format."),
            Self::Image(message) => write!(f, "pdfTeX error: {message}"),
            Self::VirtualFont(error) => write!(f, "pdfTeX error (vf): {error}"),
            Self::NativeFont => f.write_str("native font glyphs cannot be written to PDF yet"),
            Self::NativeFontFile { font, reason } => write!(f, "the font {font} cannot be embedded in the PDF: {reason}"),
        }
    }
}

impl std::error::Error for PdfError {}

/// The largest offset of a classic cross-reference table.
const MAX_PDF: u64 = 9_999_999_999;

/// The document-level state the PDF writer reads at the end of the job:
/// \pdfobj objects, \pdfcatalog, \pdfinfo, \pdfnames, \pdftrailer,
/// \pdfpagesattr, color stacks and \pdfglyphtounicode.
#[derive(Clone, Debug, Default)]
pub struct Document {
    pub(crate) settings: Arc<PdfSettings>,
    pub(crate) gen_to_unicode: bool,
    /// NTPF 1.4, pdfTeX mode: each Type 1 font's /ToUnicode covers its
    /// whole encoding and is laid out as pdfTeX writes it.
    pub(crate) ptex_cmap: bool,
    /// The job has no NATIVE fonts, so no page has native glyphs.
    pub(crate) no_natives: bool,
    pub(crate) pages_attr: Vec<u8>,
    pub(crate) image_options: image::ImageOptions,
    /// \pdffontattr texts by the address of their font's metrics.
    pub(crate) font_attrs: Vec<(usize, Vec<u8>)>,
    /// A XeTeX job: its pages are written as xdvipdfmx writes the XDV.
    pub(crate) xetex: bool,
    /// XeTeX mode: SETTINGS' producer, numbered job or not.
    pub(crate) xetex_producer: Option<Vec<u8>>,
    /// XeTeX mode, NTPF 1.6: a page's page_attr goes into its page object
    /// and nothing else of its PDF record counts.
    pub(crate) xetex_page_attr: bool,
    /// XeTeX mode, NTPF 1.8: pdf:majorversion and pdf:minorversion count.
    pub(crate) xetex_version: bool,
    /// \pdfinfoomitdate was positive at the end of the job.
    pub(crate) info_omit_date: bool,
    /// The numbers the job assigned beyond its object table (NTPF 1.1).
    pub(crate) numbering: Option<Numbering>,
    /// The fonts' resource names and expansions (NTPF 1.3).
    pub(crate) names: Option<FontNames>,
    /// NTPF 1.3: the descriptor a document font shares with the fonts of
    /// included pages from the same font file, by its metrics' address.
    pub(crate) shared_descriptors: HashMap<usize, usize>,
    /// NTPF 1.3: the last page is not written; its marks are the
    /// immediate forms no page shows, written after the pages.
    pub(crate) form_page: bool,
    /// NTPF 1.7: XeTeX mode's forms, on that last page, and specials that
    /// name the job's objects.
    pub(crate) xetex_forms: bool,
    /// The forms written even when nothing names them.
    pub(crate) immediate_forms: Vec<i32>,
    /// The most bytes of the PDF the caller can take.
    pub(crate) most: Option<u64>,
    /// NTPF 1.8, pdfTeX mode: how the file is written.
    pub(crate) format: Option<FileFormat>,
    /// The streams earlier renders compressed.
    pub(crate) packed: Option<Arc<Mutex<packed::PackedStreams>>>,
}

/// NTPF 1.8: SETTINGS' last three fields. A job without them has
/// `%PDF-1.5` and compresses only fonts and Type 3 characters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileFormat {
    /// \pdfcompresslevel, 0 to 9.
    pub(crate) level: u8,
    /// The PDF version: 1 to 9, 0 to 9.
    pub(crate) version: (u8, u8),
}

/// NTPF 1.3: each font's resource name /F⟨n⟩ and expansion, by the
/// address of its metrics. With them a stream lists a font once per name,
/// in the order it first selects it, ends its TJ at every change of font
/// and writes Tf only for a new name or size.
#[derive(Clone, Debug, Default)]
pub struct FontNames {
    pub(crate) fonts: HashMap<usize, FontName>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FontName {
    /// The n of /F⟨n⟩.
    pub(crate) name: u32,
    /// Thousandths; 0 for a font that is not expanded.
    pub(crate) expand: i32,
    /// An expanded font's base, by the address of its metrics.
    pub(crate) base: Option<usize>,
}

/// The object numbers a job assigns as pdfTeX does, beyond its object
/// table: with them the writer numbers no object of 1..=last itself,
/// and leaves free the numbers it does not write.
#[derive(Clone, Debug, Default)]
pub struct Numbering {
    /// The job's last number, reserved or not.
    pub(crate) last: usize,
    /// The trailer's /ID value, written as it is.
    pub(crate) id: Option<Vec<u8>>,
    /// NTPF 1.4: /PTEX.Fullbanner's text, written in parentheses.
    pub(crate) banner: Option<Vec<u8>>,
    /// NTPF 1.4: /Producer's text, written in parentheses; with it the
    /// information dictionary is laid out as pdfTeX lays it out.
    pub(crate) producer: Option<Vec<u8>>,
    /// NTPF 1.4: the alpha group's number, when the backend writes it.
    pub(crate) alpha_group: Option<usize>,
    /// By page index.
    pub(crate) pages: Vec<Option<PageNumbers>>,
    /// Font dictionaries by the address of a font's metrics.
    pub(crate) font_dicts: HashMap<usize, usize>,
    /// Fonts whose dictionary has no /ToUnicode (\pdfnobuiltintounicode).
    pub(crate) no_tounicode: std::collections::HashSet<usize>,
    /// The resources dictionary of a form, by the form's object.
    pub(crate) form_resources: HashMap<i32, usize>,
    /// The objects an image's writing makes, in the order it makes them.
    pub(crate) image_objects: HashMap<i32, Vec<usize>>,
}

/// A shipped page's own numbers: its resources dictionary, its content
/// stream and the /Pages node it starts.
#[derive(Clone, Copy, Debug)]
pub struct PageNumbers {
    pub(crate) resources: usize,
    pub(crate) contents: usize,
    pub(crate) node: Option<usize>,
    /// NTPF 1.4: the page's /Group and the image it comes from (0: the
    /// alpha group).
    pub(crate) group: Option<(usize, u32)>,
}

impl Document {
    /// The job's clock: its \time, \day, \month, \year and the PDF's
    /// dates.
    pub fn clock(&self) -> &crate::clock::JobClock {
        &self.settings.clock
    }
}

impl Document {
    /// The \pdfglyphtounicode table the job built, or none when
    /// \pdfgentounicode was not positive at the end.
    pub fn glyph_unicode(&self) -> GlyphUnicode<'_> {
        if !self.gen_to_unicode {
            return GlyphUnicode::default();
        }
        GlyphUnicode::from_pairs(
            self.settings
                .glyph_unicode
                .iter()
                .filter_map(|(name, value)| Some((std::str::from_utf8(name).ok()?, std::str::from_utf8(value).ok()?))),
        )
    }
}

/// Pages with a fixed paper, as an INITEX or plain job without pdfTeX's
/// page parameters.
pub fn write(
    pages: &[Page<'_>],
    fonts: &[Type1Font<'_>],
    unicode: &GlyphUnicode<'_>,
    paper: Paper,
) -> Result<Vec<u8>, PdfError> {
    if paper.width < 0 || paper.height < 0 {
        return Err(PdfError::InvalidPaperSize);
    }
    if pages.is_empty() {
        return Ok(Vec::new());
    }
    write_named(pages, fonts, unicode, paper, None, None)
}

/// As `write`, with NTPF 1.3's font names and 1.8's file format.
pub(crate) fn write_named(
    pages: &[Page<'_>],
    fonts: &[Type1Font<'_>],
    unicode: &GlyphUnicode<'_>,
    paper: Paper,
    names: Option<FontNames>,
    format: Option<FileFormat>,
) -> Result<Vec<u8>, PdfError> {
    if paper.width < 0 || paper.height < 0 {
        return Err(PdfError::InvalidPaperSize);
    }
    if pages.is_empty() {
        return Ok(Vec::new());
    }
    let document = Document { names, format, ..Document::default() };
    write_pages(pages, 0..pages.len(), fonts, unicode, &document, |_| Ok(paper), paper.derives_size(), false)
}

/// A job's pages as pdfTeX writes them in PDF mode: each page's size and
/// origin are the \pdfpagewidth, \pdfpageheight, \pdfhorigin and
/// \pdfvorigin of its shipout, with the job's objects and catalog.
pub fn write_document(
    pages: &[Page<'_>],
    document: &Document,
    fonts: &[Type1Font<'_>],
) -> Result<Vec<u8>, PdfError> {
    write_document_with_virtual_fonts(pages, document, fonts, &[])
}

/// As write_document, where glyphs of the fonts in `virtual_fonts` are
/// set as their VF packets (do_vf_packet): the base fonts' glyphs and
/// rules. `fonts` holds the Type 1 resources of the base fonts, not of
/// the virtual ones.
pub fn write_document_with_virtual_fonts<'a>(
    pages: &[Page<'a>],
    document: &Document,
    fonts: &[Type1Font<'a>],
    virtual_fonts: &[crate::vf::VirtualResource<'a>],
) -> Result<Vec<u8>, PdfError> {
    write_document_pages_with_virtual_fonts(pages, 0..pages.len(), document, fonts, virtual_fonts)
}

/// Pages `range` (0-based) of a job as a standalone PDF that renders each
/// of them as `write_document` renders it in the whole document: fonts
/// are shared and sized as in the whole document, color stacks start in
/// the state the earlier pages left, and \pdfpageref or links to pages
/// outside the range become null or the first page. A preview can swap
/// these pages in place of the same pages of a full PDF.
pub fn write_document_pages<'a>(
    pages: &[Page<'a>],
    range: std::ops::Range<usize>,
    document: &Document,
    fonts: &[Type1Font<'a>],
) -> Result<Vec<u8>, PdfError> {
    write_document_pages_with_virtual_fonts(pages, range, document, fonts, &[])
}

/// write_document_pages with virtual fonts, as
/// write_document_with_virtual_fonts.
pub fn write_document_pages_with_virtual_fonts<'a>(
    pages: &[Page<'a>],
    range: std::ops::Range<usize>,
    document: &Document,
    fonts: &[Type1Font<'a>],
    virtual_fonts: &[crate::vf::VirtualResource<'a>],
) -> Result<Vec<u8>, PdfError> {
    write_range(pages, range, document, fonts, virtual_fonts, false)
}

/// write_document_pages_with_virtual_fonts for a preview: each Type 1 font
/// is subset to the glyphs the pages of `range` show (with their widths
/// and encoding), not the whole document's, so a viewer parses less. The
/// pages look the same; only the font programs and dictionaries differ.
/// pdfTeX mode only: XeTeX mode writes as write_document_pages does.
pub fn write_preview_pages_with_virtual_fonts<'a>(
    pages: &[Page<'a>],
    range: std::ops::Range<usize>,
    document: &Document,
    fonts: &[Type1Font<'a>],
    virtual_fonts: &[crate::vf::VirtualResource<'a>],
) -> Result<Vec<u8>, PdfError> {
    write_range(pages, range, document, fonts, virtual_fonts, true)
}

fn write_range<'a>(
    pages: &[Page<'a>],
    range: std::ops::Range<usize>,
    document: &Document,
    fonts: &[Type1Font<'a>],
    virtual_fonts: &[crate::vf::VirtualResource<'a>],
    range_glyphs: bool,
) -> Result<Vec<u8>, PdfError> {
    let count = pages.len() - usize::from(document.form_page);
    let range = range.start.min(count)..range.end.min(count);
    if range.is_empty() {
        return Ok(Vec::new());
    }
    if document.xetex {
        let expanded;
        let pages = if virtual_fonts.is_empty() {
            pages
        } else {
            expanded = crate::vf::expand_pages(pages, virtual_fonts).map_err(PdfError::VirtualFont)?;
            expanded.as_slice()
        };
        return xdv::gen2::write(pages, range, fonts, document);
    }
    fn has_native<'a>(marks: &[Mark<'a>], seen_forms: &mut std::collections::HashSet<*const Vec<Mark<'a>>>) -> bool {
        marks.iter().any(|mark| match mark {
            Mark::NativeGlyphs { .. } => true,
            Mark::Form { marks, .. } => seen_forms.insert(Arc::as_ptr(marks)) && has_native(marks, seen_forms),
            _ => false,
        })
    }
    // TODO: CIDFontType2/0 subsets with Identity-H and ToUnicode, as xdvipdfmx.
    let mut seen_forms = std::collections::HashSet::new();
    if !document.no_natives && pages.iter().any(|page| has_native(&page.marks, &mut seen_forms)) {
        return Err(PdfError::NativeFont);
    }
    let expanded;
    let pages = if virtual_fonts.is_empty() {
        pages
    } else {
        expanded = crate::vf::expand_pages(pages, virtual_fonts).map_err(PdfError::VirtualFont)?;
        expanded.as_slice()
    };
    let unicode = document.glyph_unicode();
    write_pages(pages, range, fonts, &unicode, document, |page| {
        let pdf = page.pdf.as_ref().ok_or(PdfError::DviPage)?;
        Ok(Paper {
            width: pdf.page_width,
            height: pdf.page_height,
            horizontal_origin: pdf.h_origin,
            vertical_origin: pdf.v_origin,
        })
    }, true, range_glyphs)
}

fn write_pages(
    pages: &[Page<'_>],
    range: std::ops::Range<usize>,
    fonts: &[Type1Font<'_>],
    unicode: &GlyphUnicode<'_>,
    document: &Document,
    paper_of: impl Fn(&Page<'_>) -> Result<Paper, PdfError>,
    media_box_per_page: bool,
    range_glyphs: bool,
) -> Result<Vec<u8>, PdfError> {
    let mut indices = HashMap::new();
    for (index, font) in fonts.iter().enumerate() {
        if indices.insert(font_key(font.font), index).is_some() {
            return Err(PdfError::DuplicateFont);
        }
    }
    // pdf_init_font: a font shares the PDF font of the first font used
    // before it with the same name (one TFM loaded at several sizes);
    // the shared object's widths are that first font's.
    let mut base: Vec<Option<usize>> = vec![None; fonts.len()];
    let mut first_used = Vec::new();
    let mut used = vec![[false; 256]; fonts.len()];
    // NTPF 1.3: an expanded font shares its base font's dictionary.
    let names = document.names.as_ref();
    let alias: Vec<Option<usize>> = fonts
        .iter()
        .map(|resource| {
            let base = names?.fonts.get(&font_address(resource.font))?.base?;
            indices.get(&(base as *const Font)).copied()
        })
        .collect();
    let mut seen_forms = std::collections::HashSet::new();
    for page in pages {
        scan_glyphs(page.marks(), fonts, &indices, &alias, &mut base, &mut first_used, &mut used, &mut seen_forms)?;
    }
    // The fonts the written pages show; each is the whole document's.
    let mut needed = vec![false; fonts.len()];
    let mut seen_forms = std::collections::HashSet::new();
    for page in &pages[range.clone()] {
        fonts_shown(page.marks(), &indices, &base, &mut needed, &mut seen_forms);
    }
    let form_page = pages.last().filter(|_| document.form_page);
    if let Some(page) = form_page {
        fonts_shown(page.marks(), &indices, &base, &mut needed, &mut seen_forms);
    }
    let mut pdf = Pdf::new(document.format);
    pdf.packed.clone_from(&document.packed);
    pdf.most = document.most.map_or(MAX_PDF, |most| most.min(MAX_PDF));
    // The job's object numbers are pdfTeX's: objects 1..=n are its own.
    let settings = &document.settings;
    let numbering = document.numbering.as_ref();
    for _ in &settings.objects {
        pdf.reserve();
    }
    pdf.free_gaps = numbering.is_some();
    // NTPF 1.4: the alpha group, unless an image's copied group takes
    // its number (that group is then the pages' group).
    pdf.alpha_group = numbering
        .and_then(|numbering| numbering.alpha_group)
        .filter(|group| !numbering.is_some_and(|numbering| numbering.image_objects.values().any(|parts| parts.contains(group))));
    let mut records = Records::write_objects(&mut pdf, settings, false)?;
    let catalog = pdf.reserve();
    // With the job's numbers the tree is pdfTeX's: leaves the job
    // numbered, parents of six made at the end.
    let page_tree = if numbering.is_some() { None } else { Some(pdf.reserve()) };
    // writefont.c: Type 1 fonts from one font file share a font
    // descriptor and the embedded program (lookup_fd_entry by ff_name);
    // pdfTeX writes the font dictionaries from pdf_font_list, newest
    // first, so the font whose first use came last makes the descriptor:
    // its TFM gives /Ascent, /CapHeight, /Descent and /XHeight for all
    // (a TS1 font, without h, H and y, gives zeros to the T1 font).
    let mut makers: HashMap<(&str, [usize; 3]), usize> = HashMap::new();
    for &index in first_used.iter().rev() {
        if used[index].iter().any(|used| *used) {
            makers.entry((fonts[index].name, fonts[index].lengths)).or_insert(index);
        }
    }
    // A preview's pages carry only their own glyphs: the subsets, widths
    // and encodings are those of the range, not of the whole document.
    if range_glyphs {
        let mut range_used = vec![[false; 256]; fonts.len()];
        let mut seen_forms = std::collections::HashSet::new();
        let (mut base, mut first_used) = (base.clone(), first_used.clone());
        for page in pages[range.clone()].iter().chain(form_page) {
            scan_glyphs(page.marks(), fonts, &indices, &alias, &mut base, &mut first_used, &mut range_used, &mut seen_forms)?;
        }
        used = range_used;
    }
    let mut descriptors: HashMap<(&str, [usize; 3]), (usize, String)> = HashMap::new();
    // writet1.c subsets a font file once, to the glyphs of every font
    // sharing it; writefont.c's tags never repeat within the file.
    let mut glyphs: HashMap<(&str, [usize; 3]), Glyphs> = HashMap::new();
    for ((resource, slots), needed) in fonts.iter().zip(&used).zip(&needed) {
        if !*needed {
            continue;
        }
        let entry = glyphs.entry((resource.name, resource.lengths)).or_default();
        for (code, _) in slots.iter().enumerate().filter(|(_, used)| **used) {
            // writet1.c marks .notdef in a program's own encoding only.
            if resource.names[code].is_none() && resource.embedded && !resource.map_encoding {
                entry.shown.insert(".notdef");
            }
            if let Some(name) = resource.names[code] {
                entry.shown.insert(name);
                if !entry.codes.iter().any(|(other, _)| usize::from(*other) == code) {
                    entry.codes.push((code as u8, name));
                }
            }
        }
    }
    note_undrawn(fonts, &used, &needed, &base);
    undrawn::find(pages[range.clone()].iter().map(|page| page.marks()), &HashMap::new(), form_page.into_iter().flat_map(|page| page.marks()));
    let mut tags = std::collections::HashSet::new();
    let mut imports = image::Imports::default();
    // NTPF 1.3: the descriptors of the included pages' fonts come first,
    // in the order the job numbered them, whichever pages are written.
    if numbering.is_some() {
        let mut replaced: Vec<&image::ReplacedFontRef> = settings
            .objects
            .iter()
            .filter_map(|object| match object {
                PdfObject::Image { image, .. } => match &image.kind {
                    image::ImageKind::Pdf(included) => Some(included.fonts.iter()),
                    _ => None,
                },
                _ => None,
            })
            .flatten()
            .filter(|font| font.numbers.is_some())
            .collect();
        replaced.sort_by_key(|font| font.numbers.map(|numbers| numbers.dict));
        for font in replaced {
            imports.fonts.register(&mut pdf, font);
        }
    }
    let mut deferred: Vec<(usize, String, usize)> = Vec::new();
    let resource_ids = fonts
        .iter()
        .zip(used)
        .zip(&needed)
        .map(|((resource, slots), needed)| {
            if *needed && slots.iter().any(|used| *used) {
                // writefont.c: the dictionary ends with the first TeX
                // font's \pdffontattr.
                let attr = document
                    .font_attrs
                    .iter()
                    .find(|(address, _)| *address == font_address(resource.font))
                    .map(|(_, text)| text.as_slice());
                let maker = &fonts[makers[&(resource.name, resource.lengths)]];
                let shared = &glyphs[&(resource.name, resource.lengths)];
                let address = font_address(resource.font);
                let number = numbering.and_then(|numbering| numbering.font_dicts.get(&address).copied());
                let unicode = match numbering {
                    Some(numbering) if numbering.no_tounicode.contains(&address) => &GlyphUnicode::default(),
                    _ if resource.no_tounicode => &GlyphUnicode::default(),
                    _ => unicode,
                };
                let file = document
                    .shared_descriptors
                    .get(&address)
                    .copied()
                    .filter(|&descriptor| imports.fonts.add_glyphs(descriptor, shared.shown.iter().copied()));
                if let Some(bitmap) = &resource.bitmap {
                    let name = names.and_then(|names| names.fonts.get(&address)).map(|named| named.name);
                    return bitmap_font_objects(&mut pdf, resource.font, bitmap, &slots, name, attr, number).map(Some);
                }
                font_objects(&mut pdf, resource, &slots, unicode, attr, &mut descriptors, maker, shared, &mut tags, number, file, &mut deferred, document.ptex_cmap).map(Some)
            } else {
                Ok(None)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut kids = String::new();
    // The leaves of a numbered tree: node, page objects.
    let mut leaves: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut content = Vec::new();
    let mut stacks = ColorStacks::new(settings);
    stacks.short = document.format.is_some();
    let mut first_paper = None;
    let mut first_page_object = None;
    for page in &pages[..range.start] {
        advance_color_stacks(page.marks(), &mut stacks);
    }
    for (page_index, page) in pages.iter().enumerate().take(range.end).skip(range.start) {
        content.clear();
        let paper = paper_of(page)?;
        if paper.width < 0 || paper.height < 0 {
            return Err(PdfError::InvalidPaperSize);
        }
        first_paper.get_or_insert(paper);
        let page_paper = paper.for_page(page)?;
        let page_number = page_index as i32 + 1;
        let number = records.page_object(&mut pdf, page_number);
        first_page_object.get_or_insert(number);
        let mut resources = Resources { fonts: vec![false; fonts.len()], ..Resources::default() };
        page_content(page.marks(), page_paper, page.pdf.is_some(), &indices, names, &mut resources, &mut stacks, &mut content, settings)?;
        let own = numbering.and_then(|numbering| numbering.pages.get(page_index).copied().flatten());
        let stream = own.map_or_else(|| pdf.reserve(), |own| own.contents);
        pdf.own_stream(stream, &content)?;
        let mut font_resources = font_entries(&resources, names.is_some(), &base, &resource_ids)?;
        if resources.space {
            font_resources.push_str(&stacks.space_entry(&mut pdf));
        }
        let xobjects = XObjects { written: &mut records.written, imports: &mut imports }.write(&mut pdf, &resources, settings, document, fonts, &indices, &base, &resource_ids, &mut stacks)?;
        let media_box = if media_box_per_page || paper.derives_size() {
            format!(
                " /MediaBox [0 0 {} {}]",
                bp(i64::from(page_paper.width), 3),
                bp(i64::from(page_paper.height), 3),
            )
        } else {
            String::new()
        };
        let (attr, extra_resources) = match &page.pdf {
            Some(pdf) => (spaced(&pdf.page_attr), spaced(&pdf.page_resources)),
            None => (String::new(), String::new()),
        };
        // <Write out PDF annotations>, <… link annotations> and <… mark
        // destinations>, with pdf_origin_v at the page height.
        let list = records.write_page(&mut pdf, page.marks(), page_paper, number)?;
        let annots = if list.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = list.iter().map(|number| format!("{number} 0 R")).collect();
            format!(" /Annots [ {} ]", list.join(" "))
        };
        let resources = format!("<< /Font <<{font_resources} >>{xobjects}{extra_resources} >>");
        let (parent, resources) = match (page_tree, numbering) {
            (Some(page_tree), _) => (page_tree, resources),
            (None, Some(numbering)) => {
                let node = numbering.pages[..=page_index]
                    .iter()
                    .rev()
                    .find_map(|own| own.and_then(|own| own.node))
                    .ok_or(PdfError::SizeLimit)?;
                match leaves.last_mut() {
                    Some((last, kids)) if *last == node => kids.push(number),
                    _ => leaves.push((node, vec![number])),
                }
                let own = own.ok_or(PdfError::SizeLimit)?;
                pdf.object(own.resources, &resources)?;
                (node, format!("{} 0 R", own.resources))
            }
            (None, None) => unreachable!(),
        };
        // NTPF 1.4: the page group, before /Annots as pdfTeX orders them.
        let group = own.and_then(|own| own.group).map_or_else(String::new, |(group, _)| format!(" /Group {group} 0 R"));
        pdf.object(number, &format!(
            "<< /Type /Page /Parent {parent} 0 R{media_box}{attr}{group}{annots} /Resources {resources} /Contents {stream} 0 R >>"
        ))?;
        std::fmt::Write::write_fmt(&mut kids, format_args!("{number} 0 R ")).unwrap();
    }
    let paper = first_paper.expect("at least one page");
    let media_box = if media_box_per_page || paper.derives_size() {
        String::new()
    } else {
        format!(
            " /MediaBox [0 0 {} {}]",
            bp(i64::from(paper.width), 3),
            bp(i64::from(paper.height), 3),
        )
    };
    let page_tree = match page_tree {
        Some(page_tree) => {
            pdf.object(
                page_tree,
                &format!(
                    "<< /Type /Pages /Count {}{media_box}{} /Kids [{kids}] >>",
                    range.len(),
                    spaced(&document.pages_attr),
                ),
            )?;
            page_tree
        }
        None => page_nodes(&mut pdf, leaves, &media_box, &document.pages_attr)?,
    };
    // NTPF 1.3: immediate forms that no written page showed.
    if let Some(page) = form_page {
        let mut resources = Resources { fonts: vec![false; fonts.len()], ..Resources::default() };
        for mark in page.marks() {
            if let Mark::Form { object, marks, .. } = mark {
                resources.forms.push((*object, marks.clone()));
            }
        }
        XObjects { written: &mut records.written, imports: &mut imports }.write(&mut pdf, &resources, settings, document, fonts, &indices, &base, &resource_ids, &mut stacks)?;
    }
    // pdf_fix_dest: a destination referenced but never shipped points at
    // the first page.
    let first_page = first_page_object.expect("at least one page");
    records.finish(&mut pdf, settings, numbering.is_some(), range.clone(), first_page)?;
    let spare = std::mem::take(&mut pdf.spare);
    pdf.preset.extend(spare);
    imports.flush(&mut pdf)?;
    pdf.preset.clear();
    // NTPF 1.4: page groups no image's writing wrote: the alpha group
    // (no image with an alpha channel written), or a copy of a PDF image's
    // group under a number its writing did not take.
    if let Some(numbering) = numbering {
        for own in numbering.pages[range.start.min(numbering.pages.len())..range.end.min(numbering.pages.len())].iter().flatten() {
            match own.group {
                // Also when a PDF image's group was to take the number but
                // that image is not written here.
                Some((group, 0)) if !pdf.is_written(group) => {
                    pdf.alpha_group = Some(group);
                    pdf.write_alpha_group()?;
                }
                Some((group, source)) if source != 0 && !pdf.is_written(group) => {
                    if let Some(PdfObject::Image { image, .. }) = settings.object(source as i32) {
                        image::write_page_group(&mut pdf, &mut imports, group, image).map_err(|error| image::write_error(error, image, source as usize))?;
                    }
                }
                _ => {}
            }
        }
    }
    imports.fonts.finish(&mut pdf, &settings.objects)?;
    if let Some(number) = stacks.space_font {
        write_space_font(&mut pdf, number)?;
    }
    // NTPF 1.3: the document's fonts that share a descriptor take its
    // /FontName.
    for (number, text, descriptor) in deferred {
        let name = imports.fonts.font_names.get(&descriptor).ok_or(PdfError::MissingFont)?;
        pdf.object(number, &text.replace(SHARED_NAME, &String::from_utf8_lossy(name)))?;
    }
    let entries = records.catalog_entries(&mut pdf, settings)?;
    pdf.object(catalog, &format!("<< /Type /Catalog /Pages {page_tree} 0 R{entries} >>"))?;
    // pdfTeX's Info: \pdfinfo, then the job's start as /CreationDate
    // and /ModDate unless \pdfinfo gave them or \pdfinfoomitdate is set.
    let mut info_text = spaced(&settings.info);
    if !document.info_omit_date {
        let date = settings.clock.pdftex_date();
        let given = |key: &[u8]| settings.info.windows(key.len()).any(|window| window == key);
        if !given(b"/CreationDate") {
            info_text.push_str(&format!(" /CreationDate ({date})"));
        }
        if !given(b"/ModDate") {
            info_text.push_str(&format!(" /ModDate ({date})"));
        }
    }
    let numbering = document.numbering.as_ref();
    let info = if let Some(producer) = numbering.and_then(|numbering| numbering.producer.as_ref()) {
        // NTPF 1.4: pdfTeX's layout, one entry a line: /Producer, the
        // \pdfinfo text, /Creator, the dates, /Trapped, the banner; a
        // default entry the text names (its key with the slash, anywhere
        // in the text) is left out.
        let given = |key: &[u8]| settings.info.windows(key.len()).any(|window| window == key);
        let date = settings.clock.pdftex_date();
        let mut text = b"<<\n".to_vec();
        if !given(b"/Producer") {
            text.extend_from_slice(b"/Producer (");
            text.extend_from_slice(producer);
            text.extend_from_slice(b")\n");
        }
        if !settings.info.is_empty() {
            text.extend_from_slice(&settings.info);
            text.push(b'\n');
        }
        if !given(b"/Creator") {
            text.extend_from_slice(b"/Creator (TeX)\n");
        }
        if !document.info_omit_date {
            for key in ["/CreationDate", "/ModDate"] {
                if !given(key.as_bytes()) {
                    text.extend_from_slice(format!("{key} ({date})\n").as_bytes());
                }
            }
        }
        if !given(b"/Trapped") {
            text.extend_from_slice(b"/Trapped /False\n");
        }
        if let Some(banner) = numbering.and_then(|numbering| numbering.banner.as_ref()) {
            text.extend_from_slice(b"/PTEX.Fullbanner (");
            text.extend_from_slice(banner);
            text.extend_from_slice(b")\n");
        }
        text.extend_from_slice(b">>");
        let info = pdf.reserve();
        pdf.object_bytes(info, &text)?;
        Some(info)
    } else if info_text.is_empty() {
        None
    } else {
        let info = pdf.reserve();
        pdf.object(info, &format!("<<{info_text} >>"))?;
        Some(info)
    };
    let id = numbering
        .and_then(|numbering| numbering.id.as_deref())
        .map_or_else(String::new, |id| format!(" /ID {}", String::from_utf8_lossy(id)));
    pdf.finish(catalog, info, &format!("{id}{}", spaced(&settings.trailer)))
}

/// The job's objects and the pages' annotations and destinations, as
/// pdfTeX writes them: one writer for both engines (XeTeX mode writes them
/// before its fonts and pages, see xetex_records).
struct Records {
    written: Vec<bool>,
    page_numbers: HashMap<i32, usize>,
    dest_numbers: HashMap<DestId, usize>,
    dest_names: Vec<(Arc<[u8]>, usize)>,
    dests_shipped: std::collections::HashSet<DestId>,
    annotations_used: std::collections::HashSet<i32>,
    /// XeTeX mode: written as the XDV driver writes them (NTPF 1.5).
    xetex: bool,
}

impl Records {
    /// The job's objects 1..=n that are written as they are, then its
    /// actions.
    fn write_objects(pdf: &mut Pdf, settings: &PdfSettings, xetex: bool) -> Result<Self, PdfError> {
        let mut records = Self {
            written: vec![false; settings.objects.len()],
            page_numbers: HashMap::new(),
            dest_numbers: HashMap::new(),
            dest_names: Vec::new(),
            dests_shipped: std::collections::HashSet::new(),
            annotations_used: std::collections::HashSet::new(),
            xetex,
        };
        for (index, object) in settings.objects.iter().enumerate() {
            let number = index + 1;
            match object {
                PdfObject::Raw { data: Some(data), stream, attr } if *stream => {
                    let attributes = if attr.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", String::from_utf8_lossy(attr))
                    };
                    pdf.stream(number, &attributes, &[data])?;
                }
                PdfObject::Raw { data: Some(data), .. } => pdf.object_bytes(number, data)?,
                PdfObject::Direct(data) => pdf.object_bytes(number, data.strip_suffix(b"\n").unwrap_or(data))?,
                PdfObject::Title(text) => {
                    let mut out = Vec::new();
                    crate::expand::pdf::pdf_string(text, &mut out);
                    pdf.object_bytes(number, &out)?;
                }
                PdfObject::Page(page) => {
                    records.page_numbers.insert(*page, number);
                    continue;
                }
                PdfObject::Dest(id) => {
                    records.dest_numbers.insert(id.clone(), number);
                    continue;
                }
                _ => continue,
            }
            records.written[index] = true;
        }
        // NTPF 1.3: actions, once every page's and destination's number is
        // known.
        for (index, object) in settings.objects.iter().enumerate() {
            if let PdfObject::Action(action) = object {
                let mut text = Vec::new();
                let mut lookup = |key: ObjectKey<'_>| -> i32 { object_for(key, &mut records.page_numbers, &mut records.dest_numbers, pdf) as i32 };
                crate::expand::pdf::write_action(action, &mut text, &mut lookup);
                pdf.object_bytes(index + 1, text.strip_suffix(b"\n").unwrap_or(&text))?;
                records.written[index] = true;
            }
        }
        Ok(records)
    }

    /// A page's object: the job's (OBJECT 7) or a new one.
    fn page_object(&mut self, pdf: &mut Pdf, page_number: i32) -> usize {
        match self.page_numbers.get(&page_number) {
            Some(&number) => number,
            None => pdf.reserve(),
        }
    }

    /// A page's annotations and destinations; returns its /Annots,
    /// annotations before links.
    fn write_page(&mut self, pdf: &mut Pdf, marks: &[Mark<'_>], page_paper: Paper, number: usize) -> Result<Vec<usize>, PdfError> {
    let mut annots = Vec::new();
    let mut links = Vec::new();
    for mark in marks {
        match mark {
            Mark::Annotation(annotation) => {
                // A whatsit shipped twice gets a new object.
                let object = match annotation.object {
                    Some(object) if self.annotations_used.insert(object) => object as usize,
                    _ => pdf.reserve(),
                };
                if let Some(index) = object.checked_sub(1).filter(|index| *index < self.written.len()) {
                    self.written[index] = true;
                }
                let is_link = matches!(annotation.kind, AnnotationKind::Link { .. });
                // XeTeX mode: an annotation's text is the whole dictionary
                // (pdf:bann), without a /Type it does not give; a link
                // always has /Subtype /Link and its action as /A.
                let mut text = if self.xetex && !is_link { b"<<\n".to_vec() } else { b"<<\n/Type /Annot\n".to_vec() };
                // An empty user action is written as in pdfTeX mode.
                let user = |action: &PdfAction| matches!(action, PdfAction::User(text) if !self.xetex || text.is_empty());
                match &annotation.kind {
                    AnnotationKind::Annot(data) => {
                        text.extend_from_slice(data);
                        text.push(b'\n');
                    }
                    AnnotationKind::Link { attr, action } => {
                        if !user(action) {
                            text.extend_from_slice(b"/Subtype /Link\n");
                        }
                        if !attr.is_empty() {
                            text.extend_from_slice(attr);
                            text.push(b'\n');
                        }
                    }
                }
                let [left, top, right, bottom] = annotation.rect;
                let (x0, y0) = pdf_coordinates(page_paper, left, bottom);
                let (x1, y1) = pdf_coordinates(page_paper, right, top);
                text.extend_from_slice(format!("/Rect [{} {} {} {}]\n", bp(x0, 3), bp(y0, 3), bp(x1, 3), bp(y1, 3)).as_bytes());
                if let AnnotationKind::Link { action, .. } = &annotation.kind {
                    if !user(action) {
                        text.extend_from_slice(b"/A ");
                    }
                    let mut lookup = |key: ObjectKey<'_>| -> i32 {
                        object_for(key, &mut self.page_numbers, &mut self.dest_numbers, pdf) as i32
                    };
                    crate::expand::pdf::write_action(action, &mut text, &mut lookup);
                }
                text.extend_from_slice(b">>");
                pdf.object_bytes(object, &text)?;
                if is_link { links.push(object) } else { annots.push(object) }
            }
            Mark::Destination(dest) => {
                if !self.dests_shipped.insert(dest.id.clone()) {
                    // warn_dest_dup: "has been already used, duplicate ignored".
                    continue;
                }
                let object = object_for(ObjectKey::Dest(&dest.id), &mut self.page_numbers, &mut self.dest_numbers, pdf);
                if let Some(index) = object.checked_sub(1).filter(|index| *index < self.written.len()) {
                    self.written[index] = true;
                }
                let (x, y) = pdf_coordinates(page_paper, dest.h, dest.v);
                let [left, top, right, bottom] = dest.rect;
                let mut text = Vec::new();
                let named = matches!(dest.id, DestId::Name(_));
                if named {
                    text.extend_from_slice(b"<<\n/D ");
                }
                text.extend_from_slice(format!("[{number} 0 R ").as_bytes());
                match dest.kind {
                    DestKind::Xyz(zoom) => {
                        text.extend_from_slice(format!("/XYZ {} {} ", bp(x, 3), bp(y, 3)).as_bytes());
                        match zoom {
                            None => text.extend_from_slice(b"null"),
                            Some(zoom) => text.extend_from_slice(format!("{}.{}", zoom / 1000, zoom % 1000).as_bytes()),
                        }
                    }
                    DestKind::Fit => text.extend_from_slice(b"/Fit"),
                    DestKind::FitH => text.extend_from_slice(format!("/FitH {}", bp(y, 3)).as_bytes()),
                    DestKind::FitV => text.extend_from_slice(format!("/FitV {}", bp(x, 3)).as_bytes()),
                    DestKind::FitB => text.extend_from_slice(b"/FitB"),
                    DestKind::FitBH => text.extend_from_slice(format!("/FitBH {}", bp(y, 3)).as_bytes()),
                    DestKind::FitBV => text.extend_from_slice(format!("/FitBV {}", bp(x, 3)).as_bytes()),
                    DestKind::FitR => {
                        let (x0, y0) = pdf_coordinates(page_paper, left, bottom);
                        let (x1, y1) = pdf_coordinates(page_paper, right, top);
                        text.extend_from_slice(
                            format!("/FitR {} {} {} {}", bp(x0, 3), bp(y0, 3), bp(x1, 3), bp(y1, 3)).as_bytes(),
                        );
                    }
                }
                text.extend_from_slice(b"]");
                if named {
                    text.extend_from_slice(b"\n>>");
                }
                pdf.object_bytes(object, &text)?;
                if let DestId::Name(name) = &dest.id {
                    self.dest_names.push((name.clone(), object));
                }
            }
            _ => {}
        }
    }
        annots.extend(links);
        Ok(annots)
    }

    /// The objects no page wrote: pdf_fix_dest's destinations at the
    /// first page, unshipped page references, nulls.
    fn finish(&mut self, pdf: &mut Pdf, settings: &PdfSettings, numbered: bool, range: std::ops::Range<usize>, first_page: usize) -> Result<(), PdfError> {
        for (index, object) in settings.objects.iter().enumerate() {
            if self.written[index] {
                continue;
            }
            let number = index + 1;
            match object {
                PdfObject::Dest(_) => pdf.object(number, &format!("[{first_page} 0 R /Fit]"))?,
                PdfObject::Page(page) if *page > 0 && range.contains(&(*page as usize - 1)) => {}
                PdfObject::Outline(_) => {}
                // Numbered as pdfTeX numbers them, unwritten objects are free.
                PdfObject::Raw { .. } | PdfObject::Annot | PdfObject::Image { .. } | PdfObject::Form { .. }
                    if numbered => {}
                _ => pdf.object(number, "null")?,
            }
        }
        // Writer-made destinations that were referenced and never shipped.
        let extra: Vec<(DestId, usize)> = self.dest_numbers
            .iter()
            .filter(|(id, number)| !self.dests_shipped.contains(*id) && **number > self.written.len())
            .map(|(id, number)| (id.clone(), *number))
            .collect();
        for (_, number) in extra {
            pdf.object(number, &format!("[{first_page} 0 R /Fit]"))?;
        }
        // \pdfpageref of a page that never shipped.
        let missing: Vec<usize> = self.page_numbers
            .iter()
            .filter(|(page, _)| **page <= 0 || !range.contains(&(**page as usize - 1)))
            .map(|(_, number)| *number)
            .collect();
        for number in missing {
            if number > self.written.len() {
                pdf.object(number, "null")?;
            }
        }
        Ok(())
    }

    /// The outlines, the name tree and \pdfnames; returns the catalog's
    /// entries after /Pages.
    fn catalog_entries(&mut self, pdf: &mut Pdf, settings: &PdfSettings) -> Result<String, PdfError> {
        let outlines = write_outlines(pdf, settings, self.xetex)?;
        // <Output name tree>: the named destinations, sorted, and \pdfnames.
        self.dest_names.sort_by(|a, b| a.0.cmp(&b.0));
        let dests = if self.dest_names.is_empty() {
            None
        } else {
            let tree = pdf.reserve();
            let mut text = b"<<\n/Names [".to_vec();
            for (index, (name, number)) in self.dest_names.iter().enumerate() {
                if index > 0 {
                    text.push(b' ');
                }
                crate::expand::pdf::pdf_string(name, &mut text);
                text.extend_from_slice(format!(" {number} 0 R").as_bytes());
            }
            text.extend_from_slice(b"]\n/Limits [");
            crate::expand::pdf::pdf_string(&self.dest_names[0].0, &mut text);
            text.push(b' ');
            crate::expand::pdf::pdf_string(&self.dest_names[self.dest_names.len() - 1].0, &mut text);
            text.extend_from_slice(b"]\n>>");
            pdf.object_bytes(tree, &text)?;
            Some(tree)
        };
        let names = if settings.names.is_empty() && dests.is_none() {
            String::new()
        } else {
            let names = pdf.reserve();
            let dests = dests.map_or_else(String::new, |dests| format!(" /Dests {dests} 0 R"));
            pdf.object(names, &format!("<<{dests}{} >>", spaced(&settings.names)))?;
            format!(" /Names {names} 0 R")
        };
        let outlines = outlines.map_or_else(String::new, |outlines| format!(" /Outlines {outlines} 0 R"));
        // XeTeX mode: /OpenAction comes from the catalog's text only.
        let open_action = settings
            .open_action
            .filter(|_| !self.xetex)
            .map_or_else(String::new, |action| format!(" /OpenAction {action} 0 R"));
        Ok(format!("{outlines}{names}{}{open_action}", spaced(&settings.catalog)))
    }
}

/// XeTeX mode: the job's objects, the annotations, destinations and
/// images of pages `range`, the outlines and the name tree, written as
/// the pdfTeX-mode writer writes them, for xdvipdfmx's writer to go on
/// from; None for a job without any (its PDF is xdvipdfmx's alone).
pub(crate) fn xetex_records(
    pages: &[Page<'_>],
    interp: &xdv::doc::Interp,
    range: std::ops::Range<usize>,
    document: &Document,
) -> Result<Option<xdv::doc::Prelude>, PdfError> {
    let settings = &document.settings;
    let marked = pages[range.clone()]
        .iter()
        .any(|page| page.marks().iter().any(|mark| matches!(mark, Mark::Annotation(_) | Mark::Destination(_) | Mark::Image { .. })));
    if settings.objects.is_empty()
        && !marked
        && settings.info.is_empty()
        && settings.catalog.is_empty()
        && settings.names.is_empty()
        && settings.open_action.is_none()
        && settings.first_outline == 0
        && document.pages_attr.is_empty()
        && !document.info_omit_date
        && document.xetex_producer.is_none()
    {
        return Ok(None);
    }
    let mut pdf = Pdf::with_header(xdv::obj::HEADER);
    // Offsets of 32 bits.
    pdf.most = document.most.unwrap_or(u64::MAX).min(u64::from(u32::MAX));
    for _ in &settings.objects {
        pdf.reserve();
    }
    let mut records = Records::write_objects(&mut pdf, settings, true)?;
    let mut imports = image::Imports::default();
    let mut stacks = ColorStacks::new(settings);
    let mut write_images = |pdf: &mut Pdf, records: &mut Records, imports: &mut image::Imports, objects: &[i32]| {
        let resources = Resources { images: objects.to_vec(), ..Resources::default() };
        XObjects { written: &mut records.written, imports }
            .write(pdf, &resources, settings, document, &[], &HashMap::new(), &[], &[], &mut stacks)?;
        Ok::<_, PdfError>(image_names(settings, objects))
    };
    let mut written_pages = Vec::new();
    let mut first_page = None;
    // xdvipdfmx's sizes are in bp; sp_per_bp is dvi2pts' inverse.
    let sp = |bp: f64| (bp * 65536.0 * 72.27 / 72.0).round() as i32;
    for index in range.clone() {
        let out = &interp.pages[index];
        let paper = Paper {
            width: sp(out.media_box[2]),
            height: sp(out.media_box[3]),
            horizontal_origin: sp(out.origin.0),
            vertical_origin: sp(out.origin.1),
        };
        let number = records.page_object(&mut pdf, index as i32 + 1);
        first_page.get_or_insert(number);
        let images = write_images(&mut pdf, &mut records, &mut imports, &out.shown.images)?;
        let annots = records.write_page(&mut pdf, pages[index].marks(), paper, number)?;
        written_pages.push(xdv::doc::PreludePage {
            object: number as u32,
            annots: annots.into_iter().map(|annot| annot as u32).collect(),
            images,
        });
    }
    write_images(&mut pdf, &mut records, &mut imports, &interp.written_images)?;
    let mut special_images = std::collections::BTreeMap::new();
    for (&id, form) in interp.special_forms.iter().filter(|(_, form)| !form.shown.images.is_empty()) {
        special_images.insert(id, write_images(&mut pdf, &mut records, &mut imports, &form.shown.images)?);
    }
    let mut forms = Vec::new();
    for &object in &interp.written_forms {
        // By write_document, with the fonts.
        records.written[object as usize - 1] = true;
        forms.push(xdv::doc::PreludeForm {
            object,
            images: image_names(settings, interp.forms.get(&object).map_or(&[], |form| &form.shown.images)),
            resources: document.numbering.as_ref().and_then(|numbering| numbering.form_resources.get(&object)).map(|&number| number as u32),
        });
    }
    let numbered = document.numbering.is_some();
    records.finish(&mut pdf, settings, numbered, range, first_page.expect("at least one page"))?;
    let spare = std::mem::take(&mut pdf.spare);
    pdf.preset.extend(spare);
    imports.flush(&mut pdf)?;
    pdf.preset.clear();
    imports.fonts.finish(&mut pdf, &settings.objects)?;
    let catalog = records.catalog_entries(&mut pdf, settings)?;
    Ok(Some(xdv::doc::Prelude {
        data: pdf.data,
        offsets: pdf.offsets,
        pages: written_pages,
        forms,
        special_images,
        catalog: catalog.into_bytes(),
        info: settings.info.clone(),
        info_omit_date: document.info_omit_date,
        producer: document.xetex_producer.clone(),
        pages_attr: document.pages_attr.clone(),
    }))
}

/// The resource names of the job's images, and their objects.
fn image_names(settings: &PdfSettings, objects: &[i32]) -> Vec<(String, u32)> {
    let name = |&object: &i32| match settings.object(object) {
        Some(PdfObject::Image { image, index, .. }) => Some((image_name(image, *index), object as u32)),
        _ => None,
    };
    objects.iter().filter_map(name).collect()
}

/// pdfTeX's page tree over the leaves the job numbered: parents of six
/// kids each, up to one root, which gets \pdfpagesattr.
fn page_nodes(pdf: &mut Pdf, leaves: Vec<(usize, Vec<usize>)>, media_box: &str, pages_attr: &[u8]) -> Result<usize, PdfError> {
    // (node, kids, pages under it)
    let mut level: Vec<(usize, Vec<usize>, usize)> = leaves.into_iter().map(|(node, kids)| {
        let count = kids.len();
        (node, kids, count)
    }).collect();
    let mut parents: HashMap<usize, usize> = HashMap::new();
    let mut written = Vec::new();
    while level.len() > 1 {
        let mut next = Vec::new();
        for group in level.chunks(6) {
            let node = pdf.reserve();
            for (kid, _, _) in group {
                parents.insert(*kid, node);
            }
            next.push((node, group.iter().map(|(kid, _, _)| *kid).collect(), group.iter().map(|(_, _, count)| count).sum()));
        }
        written.extend(level);
        level = next;
    }
    let (root, root_kids, root_count) = level.pop().ok_or(PdfError::SizeLimit)?;
    for (node, kids, count) in written {
        let kids: String = kids.iter().map(|kid| format!("{kid} 0 R ")).collect();
        pdf.object(node, &format!("<< /Type /Pages /Count {count} /Kids [{kids}] /Parent {} 0 R >>", parents[&node]))?;
    }
    let kids: String = root_kids.iter().map(|kid| format!("{kid} 0 R ")).collect();
    pdf.object(root, &format!("<< /Type /Pages /Count {root_count}{media_box}{} /Kids [{kids}] >>", spaced(pages_attr)))?;
    Ok(root)
}

/// get_obj for the writer: the job's object for a page or destination,
/// or a new one.
fn object_for(
    key: ObjectKey<'_>,
    pages: &mut HashMap<i32, usize>,
    dests: &mut HashMap<DestId, usize>,
    pdf: &mut Pdf,
) -> usize {
    match key {
        ObjectKey::Page(page) => *pages.entry(page).or_insert_with(|| pdf.reserve()),
        ObjectKey::Dest(id) => *dests.entry(id.clone()).or_insert_with(|| pdf.reserve()),
    }
}

/// The fonts each glyph of the pages and their forms uses.
/// Marks `needed` for the shared fonts whose glyphs `marks` show.
fn fonts_shown<'a>(
    marks: &[Mark<'a>],
    indices: &HashMap<*const Font, usize>,
    base: &[Option<usize>],
    needed: &mut [bool],
    seen_forms: &mut std::collections::HashSet<*const Vec<Mark<'a>>>,
) {
    for mark in marks {
        match mark {
            Mark::Glyph { glyph, .. } => {
                if let Some(shared) = indices.get(&font_key(glyph.font)).and_then(|&index| base[index]) {
                    needed[shared] = true;
                }
            }
            Mark::Form { marks, .. } => {
                if seen_forms.insert(Arc::as_ptr(marks)) {
                    fonts_shown(marks, indices, base, needed, seen_forms);
                }
            }
            _ => {}
        }
    }
}

/// The color stack changes of a page not written: pdf_out_colorstack
/// without output.
fn advance_color_stacks(marks: &[Mark<'_>], stacks: &mut ColorStacks) {
    for mark in marks {
        if let Mark::Pdf { whatsit: PdfWhatsit::ColorStack { stack, command, text }, .. } = mark {
            let Some((_, current, saved)) = usize::try_from(*stack).ok().and_then(|n| stacks.stacks.get_mut(n)) else {
                continue;
            };
            match *command {
                COLORSTACK_SET => *current = text.to_vec(),
                COLORSTACK_PUSH => saved.push(std::mem::replace(current, text.to_vec())),
                COLORSTACK_POP => {
                    if let Some(previous) = saved.pop() {
                        *current = previous;
                    }
                }
                _ => {}
            }
        }
        if let Mark::Pdf { whatsit: PdfWhatsit::InterwordSpace(on), .. } = mark {
            stacks.interword = *on;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_glyphs<'a>(
    marks: &[Mark<'a>],
    fonts: &[Type1Font<'_>],
    indices: &HashMap<*const Font, usize>,
    alias: &[Option<usize>],
    base: &mut [Option<usize>],
    first_used: &mut Vec<usize>,
    used: &mut [[bool; 256]],
    seen_forms: &mut std::collections::HashSet<*const Vec<Mark<'a>>>,
) -> Result<(), PdfError> {
    // Runs of one font: its index and shared font, and the codes of each
    // font already checked against its TFM, looked up once.
    let mut last: Option<(*const Font, usize, usize)> = None;
    let mut checked = vec![[false; 256]; fonts.len()];
    for mark in marks {
        match mark {
            Mark::Glyph { glyph, .. } => {
                let key = font_key(glyph.font);
                let code = usize::from(glyph.code);
                if let Some((font, index, shared)) = last.filter(|&(font, _, _)| font == key) {
                    debug_assert_eq!(font, key);
                    if !checked[index][code] {
                        if glyph.font.glyph(glyph.code).is_none() {
                            return Err(PdfError::MissingCharacter { font: fonts[index].name.to_owned(), code: glyph.code });
                        }
                        checked[index][code] = true;
                    }
                    used[shared][code] = true;
                    continue;
                }
                let index = *indices.get(&key).ok_or(PdfError::MissingFont)?;
                if glyph.font.glyph(glyph.code).is_none() {
                    return Err(PdfError::MissingCharacter { font: fonts[index].name.to_owned(), code: glyph.code });
                }
                checked[index][code] = true;
                let mut share = |index: usize| {
                    *base[index].get_or_insert_with(|| {
                        let same = first_used.iter().copied().find(|&other: &usize| {
                            fonts[other].name == fonts[index].name && fonts[other].names == fonts[index].names
                        });
                        first_used.push(index);
                        same.unwrap_or(index)
                    })
                };
                let shared = match alias[index] {
                    // An expanded font: its base takes the first use.
                    Some(original) => {
                        let shared = share(original);
                        base[index] = Some(shared);
                        shared
                    }
                    None => share(index),
                };
                used[shared][code] = true;
                last = Some((key, index, shared));
            }
            Mark::Form { marks, .. } => {
                if seen_forms.insert(Arc::as_ptr(marks)) {
                    scan_glyphs(marks, fonts, indices, alias, base, first_used, used, seen_forms)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// NTPF 1.7: what the fonts written lack of the characters `used`: those that
/// come out as .notdef or as nothing. Of a font that is not embedded and has
/// no encoding file nothing is known. `base` has the font each one shares.
fn note_undrawn(fonts: &[Type1Font<'_>], used: &[[bool; 256]], needed: &[bool], base: &[Option<usize>]) {
    // Fonts share programs (`Type1Font::program`).
    let mut programs: HashMap<*const subset::Program, std::collections::HashSet<&[u8]>> = HashMap::new();
    for (shared, ((resource, slots), _)) in fonts.iter().zip(used).zip(needed).enumerate().filter(|(_, (_, needed))| **needed) {
        let glyphs = match resource.program().filter(|_| resource.embedded) {
            Some(program) => Some(&*programs.entry(program).or_insert_with(|| program.glyph_names())),
            None => None,
        };
        for code in (0..=255u8).filter(|&code| slots[usize::from(code)]) {
            let reason = match (&resource.bitmap, resource.names[usize::from(code)].filter(|name| *name != ".notdef")) {
                (Some(bitmap), _) => (!bitmap.has(code)).then_some(Reason::NoGlyph),
                (None, None) => (resource.embedded || resource.map_encoding).then_some(Reason::NoName),
                (None, Some(name)) => glyphs.filter(|glyphs| !glyphs.contains(name.as_bytes())).map(|_| Reason::NoGlyph),
            };
            if let Some(reason) = reason {
                for (font, _) in fonts.iter().zip(base).filter(|(_, base)| **base == Some(shared)) {
                    undrawn::lacks(font_address(font.font), code, reason);
                }
            }
        }
    }
}

/// What a page or form stream uses: fonts, and images and forms in the
/// order they first appear (pdf_ximage_list and pdf_xform_list).
#[derive(Default)]
struct Resources<'a> {
    fonts: Vec<bool>,
    /// NTPF 1.7: the back end's space font is used.
    space: bool,
    /// NTPF 1.3: each name and a font of it, in the order first selected.
    names: Vec<(u32, usize)>,
    images: Vec<i32>,
    forms: Vec<(i32, Arc<Vec<Mark<'a>>>)>,
}

/// A stream's /Font entries: one per font index as /F⟨index + 1⟩ (NTPF
/// 1.1), or one per name in the order first selected (1.3).
fn font_entries(resources: &Resources<'_>, named: bool, base: &[Option<usize>], font_ids: &[Option<usize>]) -> Result<String, PdfError> {
    let mut entries = String::new();
    let mut entry = |name: usize, index: usize| -> Result<(), PdfError> {
        let shared = base[index].ok_or(PdfError::MissingFont)?;
        let font = font_ids[shared].ok_or(PdfError::MissingFont)?;
        std::fmt::Write::write_fmt(&mut entries, format_args!(" /F{name} {font} 0 R")).unwrap();
        Ok(())
    };
    if named {
        for &(name, index) in &resources.names {
            entry(name as usize, index)?;
        }
    } else {
        for (index, present) in resources.fonts.iter().enumerate() {
            if *present {
                entry(index + 1, index)?;
            }
        }
    }
    Ok(entries)
}

/// Writes the images and forms a stream used and returns its /XObject
/// resource entry.
struct XObjects<'w> {
    written: &'w mut Vec<bool>,
    imports: &'w mut image::Imports,
}

impl XObjects<'_> {
    #[allow(clippy::too_many_arguments)]
    fn write(
        &mut self,
        pdf: &mut Pdf,
        resources: &Resources<'_>,
        settings: &PdfSettings,
        document: &Document,
        fonts: &[Type1Font<'_>],
        indices: &HashMap<*const Font, usize>,
        base: &[Option<usize>],
        font_ids: &[Option<usize>],
        stacks: &mut ColorStacks,
    ) -> Result<String, PdfError> {
        let mut entries = String::new();
        // <Write out pending images>, then <… forms>; the resource names
        // list forms first.
        for &object in &resources.images {
            let index = object as usize - 1;
            if !self.written[index] {
                self.written[index] = true;
                if let Some(PdfObject::Image { image, attr, .. }) = settings.object(object) {
                    if let Some(numbers) = document.numbering.as_ref().and_then(|numbering| numbering.image_objects.get(&object)) {
                        pdf.preset.extend(numbers);
                    }
                    image::write_image(pdf, self.imports, object as usize, image, attr, document.image_options)
                        .map_err(|error| image::write_error(error, image, object as usize))?;
                    let spare: Vec<usize> = pdf.preset.drain(..).collect();
                    pdf.spare.extend(spare);
                }
            }
        }
        for (object, marks) in &resources.forms {
            let index = *object as usize - 1;
            if self.written[index] {
                continue;
            }
            self.written[index] = true;
            let Some(PdfObject::Form { attr, resources: extra, size, .. }) = settings.object(*object) else {
                continue;
            };
            let [width, height, depth] = *size;
            let paper = Paper { width, height: height.saturating_add(depth), horizontal_origin: 0, vertical_origin: 0 };
            let mut inner = Resources { fonts: vec![false; fonts.len()], ..Resources::default() };
            let mut content = Vec::new();
            page_content(marks, paper, false, indices, document.names.as_ref(), &mut inner, stacks, &mut content, settings)?;
            let mut font_resources = font_entries(&inner, document.names.is_some(), base, font_ids)?;
            if inner.space {
                font_resources.push_str(&stacks.space_entry(pdf));
            }
            let xobjects = self.write(pdf, &inner, settings, document, fonts, indices, base, font_ids, stacks)?;
            let fonts_entry = if font_resources.is_empty() { String::new() } else { format!(" /Font <<{font_resources} >>") };
            let mut form_resources = format!("<<{}{fonts_entry}{xobjects} >>", spaced(extra));
            if let Some(&number) = document.numbering.as_ref().and_then(|numbering| numbering.form_resources.get(object)) {
                pdf.object(number, &form_resources)?;
                form_resources = format!("{number} 0 R");
            }
            let mut head = b"/Type /XObject\n/Subtype /Form\n".to_vec();
            if !attr.is_empty() {
                head.extend_from_slice(attr);
                head.push(b'\n');
            }
            head.extend_from_slice(
                format!(
                    "/BBox [0 0 {} {}]\n/FormType 1\n/Matrix [1 0 0 1 0 0]\n/Resources {form_resources}\n",
                    bp(i64::from(width), 3),
                    bp(i64::from(height) + i64::from(depth), 3),
                )
                .as_bytes(),
            );
            pdf.own_raw_stream(*object as usize, head, attr, &content)?;
        }
        if resources.images.is_empty() && resources.forms.is_empty() {
            return Ok(String::new());
        }
        entries.push_str(" /XObject <<");
        for (object, _) in &resources.forms {
            if let Some(PdfObject::Form { index, .. }) = settings.object(*object) {
                std::fmt::Write::write_fmt(&mut entries, format_args!(" /Fm{index} {object} 0 R")).unwrap();
            }
        }
        for object in &resources.images {
            if let Some(PdfObject::Image { image, index, .. }) = settings.object(*object) {
                std::fmt::Write::write_fmt(&mut entries, format_args!(" /{} {object} 0 R", image_name(image, *index))).unwrap();
            }
        }
        entries.push_str(" >>");
        Ok(entries)
    }
}

/// <Output outlines> and <Output PDF outline entries>.
/// XeTeX mode: the root has no /Type, and an entry whose action is an
/// empty user action has no /A (NTPF 1.5).
fn write_outlines(pdf: &mut Pdf, settings: &PdfSettings, xetex: bool) -> Result<Option<usize>, PdfError> {
    if settings.first_outline == 0 {
        return Ok(None);
    }
    let mut outlines: HashMap<i32, crate::expand::pdf::Outline> = settings
        .objects
        .iter()
        .enumerate()
        .filter_map(|(index, object)| match object {
            PdfObject::Outline(outline) => Some((index as i32 + 1, outline.clone())),
            _ => None,
        })
        .collect();
    // The tree as given: every link names an outline that was sent, and
    // no outline is reached twice (no cycle, no shared child).
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![settings.first_outline];
    let mut order = Vec::new();
    while let Some(first) = pending.pop() {
        let mut l = first;
        while l != 0 {
            let Some(outline) = outlines.get(&l) else {
                return Err(PdfError::Protocol(format!("outline {l} was not sent")));
            };
            if !seen.insert(l) {
                return Err(PdfError::Protocol(format!("outline {l} is reached twice")));
            }
            order.push(l);
            if outline.first != 0 {
                pending.push(outline.first);
            }
            l = outline.next;
        }
    }
    let root = pdf.reserve() as i32;
    // open_subentries, without recursion: children before their parent,
    // so each child's count is final when its parent adds it.
    let open = |outlines: &mut HashMap<i32, crate::expand::pdf::Outline>, p: i32, first: i32| -> (i32, i32) {
        let (mut k, mut l, mut last) = (0, first, 0);
        while l != 0 {
            k += 1;
            let child = outlines.get_mut(&l).unwrap();
            if child.count > 0 {
                k += child.count;
            }
            child.parent = p;
            last = l;
            l = child.next;
        }
        (k, last)
    };
    for &p in order.iter().rev() {
        let first = outlines[&p].first;
        let (k, last) = open(&mut outlines, p, first);
        let outline = outlines.get_mut(&p).unwrap();
        if first != 0 {
            outline.last = last;
        }
        outline.count = if outline.count > 0 { k } else { -k };
    }
    let (k, last) = open(&mut outlines, root, settings.first_outline);
    pdf.object(
        root as usize,
        &format!(
            "<<\n{}/First {} 0 R\n/Last {last} 0 R\n/Count {k}\n>>",
            if xetex { "" } else { "/Type /Outlines\n" },
            settings.first_outline
        ),
    )?;
    let mut numbers: Vec<i32> = outlines.keys().copied().collect();
    numbers.sort_unstable();
    for number in numbers {
        let outline = &outlines[&number];
        let no_action = xetex
            && matches!(settings.object(outline.action), Some(PdfObject::Action(PdfAction::User(text))) if text.is_empty());
        let mut text = format!("<<\n/Title {} 0 R\n", outline.title);
        if !no_action {
            text.push_str(&format!("/A {} 0 R\n", outline.action));
        }
        for (key, value) in [("Parent", outline.parent), ("Prev", outline.prev), ("Next", outline.next), ("First", outline.first), ("Last", outline.last)] {
            if value != 0 {
                text.push_str(&format!("/{key} {value} 0 R\n"));
            }
        }
        if outline.count != 0 {
            text.push_str(&format!("/Count {}\n", outline.count));
        }
        if !outline.attr.is_empty() {
            text.push_str(&String::from_utf8_lossy(&outline.attr));
            text.push('\n');
        }
        text.push_str(">>");
        pdf.object(number as usize, &text)?;
    }
    Ok(Some(root as usize))
}

/// A token-list string printed after a space, as pdfTeX prints toks
/// into a dictionary; empty stays empty.
fn spaced(text: &[u8]) -> String {
    if text.is_empty() {
        String::new()
    } else {
        format!(" {}", String::from_utf8_lossy(text))
    }
}

pub(crate) fn font_address(font: &Font) -> usize {
    std::ptr::from_ref(font) as usize
}

fn font_key(font: &Font) -> *const Font {
    std::ptr::from_ref(font)
}

/// Stands for a shared descriptor's /FontName until it is known.
const SHARED_NAME: &str = "\u{1}shared\u{1}";

#[allow(clippy::too_many_arguments)]
fn font_objects<'a>(
    pdf: &mut Pdf,
    resource: &Type1Font<'a>,
    slots: &[bool; 256],
    unicode: &GlyphUnicode<'_>,
    attr: Option<&[u8]>,
    descriptors: &mut HashMap<(&'a str, [usize; 3]), (usize, String)>,
    maker: &Type1Font<'_>,
    shared: &Glyphs<'_>,
    tags: &mut std::collections::HashSet<String>,
    number: Option<usize>,
    file: Option<usize>,
    deferred: &mut Vec<(usize, String, usize)>,
    ptex_cmap: bool,
) -> Result<usize, PdfError> {
    let first = slots.iter().position(|&used| used).unwrap();
    let last = slots.iter().rposition(|&used| used).unwrap();
    let (_, size) = font_size(resource.font);
    if size == 0 {
        return Err(PdfError::InvalidFontSize);
    }
    let mut widths = String::new();
    let mut differences = String::new();
    let mut mappings = Vec::new();
    for (code, used) in slots.iter().enumerate().take(last + 1).skip(first) {
        let width = resource
            .font
            .glyph(code as u8)
            .map_or(0, |metrics| metrics.width);
        let (amount, _) = divide_scaled(i64::from(width), size, 4);
        write!(widths, "{} ", Decimal(amount, 1)).unwrap();
        if *used {
            let name = match resource.names[code] {
                Some(name) => name,
                // NTPF 1.3: a font without its program and without an
                // encoding file has no /Encoding and no glyph names.
                None if !resource.embedded => continue,
                // As pdfTeX, whose TFM can have characters the encoding lacks.
                None => ".notdef",
            };
            write!(differences, "{code} /{name} ").unwrap();
            if let Some(hex) = unicode.get_for(resource.tfm, name) {
                mappings.push((code, hex));
            }
        }
    }
    if !resource.embedded && !resource.map_encoding && unicode.is_enabled() {
        return Err(PdfError::GlyphNamesUnknown(resource.name.to_owned()));
    }
    let (descriptor, base_font) = match descriptors.get(&(resource.name, resource.lengths)) {
        _ if file.is_some() => (file.unwrap(), SHARED_NAME.to_owned()),
        Some((descriptor, name)) => (*descriptor, name.clone()),
        None if !resource.embedded => {
            let descriptor = pdf.reserve();
            let [x1, y1, x2, y2] = maker.bbox;
            let extra = maker.x_height.map_or_else(String::new, |height| format!(" /XHeight {height}"));
            pdf.object(descriptor, &format!(
                "<< /Type /FontDescriptor /FontName /{} /Flags {} /FontBBox [{x1} {y1} {x2} {y2}] /Ascent {} /Descent {} /CapHeight {} /ItalicAngle {} /StemV {}{extra} >>",
                resource.name, resource.flags, maker.ascent, maker.descent, maker.cap_height, resource.italic_angle, maker.stem_v,
            ))?;
            descriptors.insert((resource.name, resource.lengths), (descriptor, resource.name.to_owned()));
            (descriptor, resource.name.to_owned())
        }
        None => {
            let level = pdf.font_level();
            let subset = resource.subset_for(&shared.shown, &shared.codes, tags, level);
            let file = pdf.reserve();
            let (name, charset) = match &subset {
                Some(subset) => {
                    let [length1, length2, length3] = subset.lengths;
                    pdf.stream(
                        file,
                        &format!("/Filter /FlateDecode /Length1 {length1} /Length2 {length2} /Length3 {length3} "),
                        &[&subset.packed],
                    )?;
                    (subset.name.clone(), format!(" /CharSet ({})", subset.charset))
                }
                None => {
                    let [length1, length2, length3] = resource.lengths;
                    let packed = resource.whole_packed(level);
                    pdf.stream(
                        file,
                        &format!("/Filter /FlateDecode /Length1 {length1} /Length2 {length2} /Length3 {length3} "),
                        &[&packed],
                    )?;
                    (resource.name.to_owned(), String::new())
                }
            };
            let descriptor = pdf.reserve();
            let [x1, y1, x2, y2] = resource.bbox;
            let extra = maker
                .x_height
                .map_or_else(String::new, |height| format!(" /XHeight {height}"));
            pdf.object(descriptor, &format!(
                "<< /Type /FontDescriptor /FontName /{name} /Flags {} /FontBBox [{x1} {y1} {x2} {y2}] /Ascent {} /Descent {} /CapHeight {} /ItalicAngle {} /StemV {}{extra}{charset} /FontFile {file} 0 R >>",
                maker.flags, maker.ascent, maker.descent, maker.cap_height, resource.italic_angle, maker.stem_v,
            ))?;
            descriptors.insert((resource.name, resource.lengths), (descriptor, name.clone()));
            (descriptor, name)
        }
    };
    let mapping_entry = if ptex_cmap && unicode.is_enabled() {
        // Every code of the encoding, used or not, as pdfTeX writes it.
        let mappings: Vec<(usize, std::borrow::Cow<'_, str>)> = (0..256)
            .filter_map(|code| Some((code, unicode.get_for(resource.tfm, resource.names[code]?)?)))
            .collect();
        let named = match resource.tfm {
            Some(tfm) if !resource.map_encoding => Some(format!("{tfm}-builtin")),
            _ => None,
        };
        let data = ptex_cmap_text(named.as_deref(), &mappings);
        let mapping = pdf.reserve();
        pdf.own_stream(mapping, data.as_bytes())?;
        format!(" /ToUnicode {mapping} 0 R")
    } else if mappings.is_empty() {
        String::new()
    } else {
        let data = cmap(&mappings);
        let mapping = pdf.reserve();
        pdf.own_stream(mapping, data.as_bytes())?;
        format!(" /ToUnicode {mapping} 0 R")
    };
    let font = number.unwrap_or_else(|| pdf.reserve());
    // A builtin encoding is the program's own (its subset keeps the codes
    // shown): in 1.4 pdfTeX mode no /Encoding, as pdfTeX writes it.
    let encoding = if resource.map_encoding || (resource.embedded && !ptex_cmap) {
        format!(" /Encoding << /Type /Encoding /Differences [{differences}] >>")
    } else {
        String::new()
    };
    let text = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /{} /FontDescriptor {descriptor} 0 R /FirstChar {first} /LastChar {last} /Widths [{widths}]{encoding}{mapping_entry}{} >>",
        base_font,
        // \pdffontattr after the backend's own keys; in 1.4 pdfTeX mode on
        // a line of its own, as pdfTeX writes it.
        attr.map_or_else(String::new, |text| format!("{}{}", if ptex_cmap { '\n' } else { ' ' }, String::from_utf8_lossy(text))),
    );
    match file {
        // Written once the shared descriptor has its name.
        Some(descriptor) => deferred.push((font, text, descriptor)),
        None => pdf.object(font, &text)?,
    }
    Ok(font)
}

/// `value` as pdfTeX prints it: at most `digits` decimals, no trailing
/// zeros.
fn short(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    if text == "-0" { "0".to_owned() } else { text.to_owned() }
}

/// writet3.c: a Type 3 font of the bitmaps used, each a one-bit image mask
/// in pixels. No /ToUnicode, as pdfTeX writes none.
fn bitmap_font_objects(
    pdf: &mut Pdf,
    font: &Font,
    bitmap: &bitmap::BitmapFont,
    slots: &[bool; 256],
    name: Option<u32>,
    attr: Option<&[u8]>,
    number: Option<usize>,
) -> Result<usize, PdfError> {
    let first = slots.iter().position(|&used| used).unwrap();
    let last = slots.iter().rposition(|&used| used).unwrap();
    let (_, size) = font_size(font);
    if size == 0 {
        return Err(PdfError::InvalidFontSize);
    }
    let exact = bitmap.pixel(font.size);
    // pdfTeX prints 5 decimals and divides the widths by what it printed;
    // more of them only where that would leave less than one digit.
    let scale = short(exact, if exact < 0.000_1 { 12 } else { 5 });
    let pixel: f64 = scale.parse().unwrap();
    let width = |code: u8| {
        let width = font.glyph(code).map_or(0, |metrics| metrics.width);
        short(f64::from(width) / size as f64 / pixel, 2)
    };
    let mut bbox: Option<[i32; 4]> = None;
    let mut procs = String::new();
    let mut numbers = std::collections::BTreeMap::new();
    for (code, glyph) in bitmap.used(slots) {
        let width = width(code);
        let mut content = Vec::new();
        match glyph {
            Some(glyph) => {
                let (x, y) = (glyph.left, glyph.top - glyph.height + 1);
                let [x2, y2] = [x + glyph.width + 1, y + glyph.height];
                bbox = Some(bbox.map_or([x, y, x2, y2], |[a, b, c, d]| [a.min(x), b.min(y), c.max(x2), d.max(y2)]));
                let (w, h) = (glyph.width, glyph.height);
                write!(content, "{width} 0 {x} {y} {x2} {y2} d1\nq\n{w} 0 0 {h} {x} {y} cm\nBI\n/W {w}\n/H {h}\n/IM true\n/BPC 1\n/D [1 0]\nID ").unwrap();
                content.extend_from_slice(&bitmap.rows(&glyph, false));
                content.extend_from_slice(b"\nEI\nQ\n");
            }
            None => write!(content, "{width} 0 0 0 0 0 d1\n").unwrap(),
        }
        let number = pdf.reserve();
        if pdf.format.is_some() {
            pdf.own_stream(number, &content)?;
        } else {
            // Before NTPF 1.8, at whatever level the job had.
            let packed = deflate::zlib(&content);
            if packed.len() + FLATE.len() < content.len() {
                pdf.stream(number, FLATE, &[&packed])?;
            } else {
                pdf.stream(number, "", &[&content])?;
            }
        }
        numbers.insert(code, number);
    }
    let mut widths = Vec::new();
    let mut differences = String::new();
    let mut gap = true;
    for code in first..=last {
        match numbers.get(&(code as u8)) {
            Some(number) => {
                widths.push(width(code as u8));
                write!(procs, "/a{code} {number} 0 R\n").unwrap();
                if gap {
                    write!(differences, "{}{code}", if code == first { "" } else { " " }).unwrap();
                }
                write!(differences, "/a{code}").unwrap();
                gap = false;
            }
            None => {
                widths.push("0".to_owned());
                if !gap {
                    write!(differences, " {code}/.notdef").unwrap();
                }
                gap = true;
            }
        }
    }
    let [widths_object, encoding, char_procs] = [pdf.reserve(), pdf.reserve(), pdf.reserve()];
    pdf.object(widths_object, &format!("[{} ]", widths.join(" ")))?;
    pdf.object(encoding, &format!("<<\n/Type /Encoding\n/Differences [{differences}]\n>>"))?;
    pdf.object(char_procs, &format!("<<\n{procs}>>"))?;
    let [x1, y1, x2, y2] = bbox.unwrap_or_default();
    let mut text = b"<<\n/Type /Font\n/Subtype /Type3\n".to_vec();
    if let Some(name) = name {
        writeln!(text, "/Name /F{name}").unwrap();
    }
    if let Some(attr) = attr.filter(|attr| !attr.is_empty()) {
        text.extend_from_slice(attr);
        text.push(b'\n');
    }
    write!(
        text,
        "/FontMatrix [{scale} 0 0 {scale} 0 0]\n/FontBBox [ {x1} {y1} {x2} {y2} ]\n/Resources << /ProcSet [ /PDF /ImageB ] >>\n/FirstChar {first}\n/LastChar {last}\n/Widths {widths_object} 0 R\n/Encoding {encoding} 0 R\n/CharProcs {char_procs} 0 R\n>>"
    )
    .unwrap();
    let object = number.unwrap_or_else(|| pdf.reserve());
    pdf.object_bytes(object, &text)?;
    Ok(object)
}

/// NTPF 1.7: the font of interword and fake spaces, under `number`: a
/// space without a mark, a third of an em wide as pdfTeX's dummy-space.
/// PDFKit takes no space from a font without an ascent and a descent, so
/// it has a descriptor.
fn write_space_font(pdf: &mut Pdf, number: usize) -> Result<(), PdfError> {
    let [space, unicode, descriptor] = [pdf.reserve(), pdf.reserve(), pdf.reserve()];
    pdf.own_stream(space, b"333 0 0 0 0 0 d1")?;
    pdf.own_stream(unicode, cmap(&[(32, " ".into())]).as_bytes())?;
    pdf.object(
        descriptor,
        "<<\n/Type /FontDescriptor\n/FontName /NovaTeX-Space\n/Flags 4\n/FontBBox [0 -250 1000 750]\n/ItalicAngle 0\n/Ascent 750\n/Descent -250\n/CapHeight 0\n/StemV 0\n>>",
    )?;
    pdf.object(number, &format!(
        "<<\n/Type /Font\n/Subtype /Type3\n/Name /F0\n/FontMatrix [0.001 0 0 0.001 0 0]\n/FontBBox [ 0 -250 1000 750 ]\n/Resources << >>\n/FirstChar 32\n/LastChar 32\n/Widths [333 ]\n/Encoding << /Type /Encoding /Differences [32/space] >>\n/CharProcs << /space {space} 0 R >>\n/ToUnicode {unicode} 0 R\n/FontDescriptor {descriptor} 0 R\n>>"
    ))
}

/// The glyphs every font sharing one Type 1 program shows: by name, and
/// the codes naming them for the subset's built-in encoding.
#[derive(Default)]
struct Glyphs<'a> {
    shown: std::collections::BTreeSet<&'a str>,
    codes: Vec<(u8, &'a str)>,
}

fn cmap(mappings: &[(usize, std::borrow::Cow<'_, str>)]) -> String {
    let mut content = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /NovaTeX-Unicode def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n",
    );
    for chunk in mappings.chunks(100) {
        writeln!(content, "{} beginbfchar", chunk.len()).unwrap();
        for &(slot, ref unicode) in chunk {
            writeln!(content, "<{slot:02X}> <{unicode}>").unwrap();
        }
        content.push_str("endbfchar\n");
    }
    content.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    content
}

/// A /ToUnicode CMap laid out as pdfTeX writes one for a Type 1 font
/// (measured, TeX Live 2026): `ordering` (`<tfm>-builtin`) names it
/// `TeX-<ordering>-0` with its DSC header; without one the CMap keeps
/// this backend's own name. Ranges first, then single codes, at most 100
/// a block and one block of each kind even when empty. A range joins
/// consecutive codes whose targets are consecutive single UTF-16 units,
/// at most ⌊(256 − lo)/2⌋ + 1 of them, lo the low byte of its first.
fn ptex_cmap_text(ordering: Option<&str>, mappings: &[(usize, std::borrow::Cow<'_, str>)]) -> String {
    let mut out = String::new();
    match ordering {
        Some(ordering) => {
            let name = format!("TeX-{ordering}-0");
            write!(
                out,
                "%!PS-Adobe-3.0 Resource-CMap\n%%DocumentNeededResources: ProcSet (CIDInit)\n%%IncludeResource: ProcSet (CIDInit)\n%%BeginResource: CMap ({name})\n%%Title: ({name} TeX {ordering} 0)\n%%Version: 1.000\n%%EndComments\n/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo\n<< /Registry (TeX)\n/Ordering ({ordering})\n/Supplement 0\n>> def\n/CMapName /{name} def\n/CMapType 2 def\n"
            )
            .unwrap();
        }
        None => out.push_str(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /NovaTeX-Unicode def\n/CMapType 2 def\n",
        ),
    }
    out.push_str("1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
    let unit = |hex: &str| (hex.len() == 4).then(|| u32::from_str_radix(hex, 16).ok()).flatten();
    let mut ranges = Vec::new();
    let mut singles = Vec::new();
    let mut at = 0;
    while at < mappings.len() {
        let (code, ref hex) = mappings[at];
        let mut end = at;
        if let Some(first) = unit(hex) {
            let most = (256 - (first & 0xFF) as usize) / 2 + 1;
            while end + 1 < mappings.len()
                && end + 1 - at < most
                && mappings[end + 1].0 == mappings[end].0 + 1
                && unit(&mappings[end + 1].1) == Some(first + (end + 1 - at) as u32)
            {
                end += 1;
            }
        }
        if end > at {
            ranges.push(format!("<{code:02X}> <{:02X}> <{hex}>", mappings[end].0));
        } else {
            singles.push(format!("<{code:02X}> <{hex}>"));
        }
        at = end + 1;
    }
    for (lines, kind) in [(&ranges, "bfrange"), (&singles, "bfchar")] {
        let mut chunks: Vec<&[String]> = lines.chunks(100).collect();
        if chunks.is_empty() {
            chunks.push(&[]);
        }
        for chunk in chunks {
            writeln!(out, "{} begin{kind}", chunk.len()).unwrap();
            for line in chunk {
                out.push_str(line);
                out.push('\n');
            }
            writeln!(out, "end{kind}").unwrap();
        }
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    if ordering.is_some() {
        out.push_str("%%EndResource\n%%EOF\n");
    }
    out
}

/// pdfTeX's color stacks (utils.c colstack_type) in page mode, carried
/// from page to page; an empty current string is a NULL one. With what
/// else goes from one content stream to the next.
pub(crate) struct ColorStacks {
    /// NTPF 1.7: \pdfinterwordspaceon is in force.
    interword: bool,
    /// NTPF 1.8: contents have the short form of strings and numbers.
    short: bool,
    /// The object of the back end's space font, once a stream uses it.
    space_font: Option<usize>,
    stacks: Vec<(crate::expand::pdf::ColorStackInit, Vec<u8>, Vec<Vec<u8>>)>,
}

impl ColorStacks {
    pub(crate) fn new(settings: &PdfSettings) -> Self {
        Self {
            interword: false,
            short: false,
            space_font: None,
            stacks: settings
                .color_stacks()
                .into_iter()
                .map(|init| {
                    let current = init.init.clone();
                    (init, current, Vec::new())
                })
                .collect(),
        }
    }

    /// pdf_out_colorstack's change of `stack`; the literal it writes and
    /// the stack's literal mode, if any.
    pub(crate) fn apply(&mut self, stack: i32, command: u8, text: &[u8]) -> Option<(Vec<u8>, u8)> {
        // "Color stack n is not initialized for use!" on the terminal.
        let (init, current, saved) = usize::try_from(stack).ok().and_then(|n| self.stacks.get_mut(n))?;
        let mode = init.literal_mode;
        match command {
            COLORSTACK_SET | COLORSTACK_PUSH => {
                if command == COLORSTACK_PUSH {
                    saved.push(std::mem::take(current));
                }
                *current = text.to_vec();
            }
            // "pop empty color page stack" is a warning only.
            COLORSTACK_POP => *current = saved.pop()?,
            COLORSTACK_CURRENT => {}
            _ => unreachable!("color stack command"),
        }
        (!current.is_empty()).then(|| (current.clone(), mode))
    }

    /// The /Font entry of the space font.
    fn space_entry(&mut self, pdf: &mut Pdf) -> String {
        format!(" /F0 {} 0 R", *self.space_font.get_or_insert_with(|| pdf.reserve()))
    }

    /// pdf_out_colorstack_startpage: each page-start stack's current
    /// literal and mode.
    pub(crate) fn page_start(&self) -> Vec<(Vec<u8>, u8)> {
        self.stacks
            .iter()
            .filter(|(init, current, _)| init.page_start && current.as_slice() != crate::expand::pdf::COLOR_DEFAULT && !current.is_empty())
            .map(|(init, current, _)| (current.clone(), init.literal_mode))
            .collect()
    }
}

/// The page stream's graphics state as pdfTeX tracks it: pdf_origin_h and
/// pdf_origin_v (here in PDF's upward coordinates) and the text object.
struct Content<'out> {
    out: &'out mut Vec<u8>,
    text: Text,
    origin: (i64, i64),
}

impl Content<'_> {
    /// pdf_set_origin: the CTM moves by the rounded amount it prints.
    fn set_origin(&mut self, x: i64, y: i64) {
        if (x - self.origin.0).abs() >= MIN_BP_VAL || (y - self.origin.1).abs() >= MIN_BP_VAL {
            let (dx, dx_sp) = divide_scaled(x - self.origin.0, ONE_HUNDRED_BP, 5);
            let (dy, dy_sp) = divide_scaled(y - self.origin.1, ONE_HUNDRED_BP, 5);
            let short = self.text.short;
            writeln!(self.out, "1 0 0 1 {} {} cm", Number(dx, 3, short), Number(dy, 3, short)).unwrap();
            self.origin.0 += dx_sp;
            self.origin.1 += dy_sp;
        }
    }

    /// pdf_begin_text's origin, before the first glyph of a text object.
    fn text_origin(&mut self) {
        if self.text.font.is_none() {
            // pdf_set_origin(0, cur_page_height).
            self.set_origin(0, 0);
            // pdf_tj_start_h := pdf_h := pdf_origin_h, and pdf_v: a residue
            // under min_bp_val stays in the origin.
            self.text.line_x = self.origin.0;
            self.text.line_y = self.origin.1;
        }
    }

    /// pdf_end_text.
    fn end_text(&mut self) {
        self.text.end(self.out);
    }

    /// literal(s, literal_mode, false) at (x, y).
    fn literal(&mut self, text: &[u8], mode: u8, x: i64, y: i64) {
        match mode {
            SET_ORIGIN => {
                self.end_text();
                self.set_origin(x, y);
            }
            DIRECT_PAGE => self.end_text(),
            DIRECT_ALWAYS => self.text.end_string(self.out),
            _ => unreachable!("literal mode"),
        }
        self.out.extend_from_slice(text);
        // pdf_print_nl.
        if self.out.last().is_some_and(|byte| *byte != b'\n') {
            self.out.push(b'\n');
        }
    }

    /// pdf_out_colorstack.
    fn color_stack(&mut self, stacks: &mut ColorStacks, stack: i32, command: u8, text: &[u8], x: i64, y: i64) {
        if let Some((text, mode)) = stacks.apply(stack, command, text) {
            self.literal(&text, mode, x, y);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn page_content<'a>(
    marks: &[Mark<'a>],
    paper: Paper,
    page_start: bool,
    indices: &HashMap<*const Font, usize>,
    names: Option<&FontNames>,
    resources: &mut Resources<'a>,
    stacks: &mut ColorStacks,
    out: &mut Vec<u8>,
    settings: &PdfSettings,
) -> Result<(), PdfError> {
    let mut content = Content { out, text: Text::new(stacks.short), origin: (0, 0) };
    if page_start {
        // pdf_out_colorstack_startpage, at the page's origin.
        for (text, mode) in stacks.page_start() {
            content.literal(&text, mode, 0, 0);
        }
    }
    for mark in marks {
        match mark {
            // pdf_special: specials other than pdf: literals are ignored.
            Mark::Special { .. } => {}
            &Mark::Glyph { h, v, glyph } => {
                let index = indices[&font_key(glyph.font)];
                resources.fonts[index] = true;
                let (x, y) = pdf_coordinates(paper, h, v);
                content.text_origin();
                match names.and_then(|names| names.fonts.get(&font_address(glyph.font))) {
                    Some(named) => {
                        if !resources.names.iter().any(|(name, _)| *name == named.name) {
                            resources.names.push((named.name, index));
                        }
                        resources.space |= content.text.glyph_named(content.out, *named, content.origin, x, y, glyph, stacks.interword);
                    }
                    None => content.text.glyph(content.out, index, x, y, glyph),
                }
            }
            &Mark::Rule { h, v, width, height, .. } => {
                content.end_text();
                let (x, y) = pdf_coordinates(paper, h, v);
                write_rule(content.out, x - content.origin.0, y - content.origin.1, width, height, stacks.short);
            }
            Mark::Pdf { h, v, whatsit } => {
                let (x, y) = pdf_coordinates(paper, *h, *v);
                match whatsit {
                    PdfWhatsit::Literal { mode, text } => content.literal(text, *mode, x, y),
                    PdfWhatsit::ColorStack { stack, command, text } => {
                        content.color_stack(stacks, *stack, *command, text, x, y);
                    }
                    PdfWhatsit::SetMatrix(text) => {
                        // pdf_out_setmatrix: four numbers, then " 0 0 cm".
                        set_matrix(text)?;
                        let mut text = text.to_vec();
                        text.extend_from_slice(b" 0 0 cm");
                        content.literal(&text, SET_ORIGIN, x, y);
                    }
                    PdfWhatsit::Save => content.literal(b"q", SET_ORIGIN, x, y),
                    PdfWhatsit::Restore => content.literal(b"Q", SET_ORIGIN, x, y),
                    PdfWhatsit::InterwordSpace(on) => stacks.interword = *on,
                    PdfWhatsit::FakeSpace => {
                        content.text_origin();
                        content.text.fake_space(content.out, content.origin, x, y);
                        resources.space = true;
                    }
                    _ => {}
                }
            }
            &Mark::Image { h, v, object, width, height } => {
                // out_image.
                if !matches!(settings.object(object), Some(PdfObject::Image { .. })) {
                    continue;
                }
                content.end_text();
                let (x, y) = pdf_coordinates(paper, h, v);
                let (x, y) = (x - content.origin.0, y - content.origin.1);
                if !resources.images.contains(&object) {
                    resources.images.push(object);
                }
                content.out.extend(image_placement(settings, object, width, height, x, y, false).unwrap_or_default());
            }
            Mark::Form { h, v, object, marks } => {
                // out_form.
                let Some(PdfObject::Form { index, .. }) = settings.object(*object) else {
                    continue;
                };
                content.end_text();
                let (x, y) = pdf_coordinates(paper, *h, *v);
                if !resources.forms.iter().any(|(other, _)| other == object) {
                    resources.forms.push((*object, marks.clone()));
                }
                content.out.extend_from_slice(
                    format!(
                        "q\n1 0 0 1 {} {} cm\n/Fm{index} Do\nQ\n",
                        print_bp(x - content.origin.0),
                        print_bp(y - content.origin.1)
                    )
                    .as_bytes(),
                );
            }
            Mark::Annotation(_) | Mark::Destination(_) | Mark::SavePos { .. } | Mark::Missing(_) => {}
            // Refused by write_document_with_virtual_fonts.
            Mark::NativeGlyphs { .. } => {}
        }
    }
    content.end_text();
    Ok(())
}

/// pdf_print_real: m/10^d with trailing zeros dropped.
struct Real(i64, u32);

impl fmt::Display for Real {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (mut m, mut d) = (self.0, self.1);
        if m < 0 {
            f.write_str("-")?;
            m = -m;
        }
        let ten = |d: u32| 10_i64.pow(d);
        write!(f, "{}", m / ten(d))?;
        m %= ten(d);
        if m > 0 {
            f.write_str(".")?;
            d -= 1;
            while m < ten(d) {
                f.write_str("0")?;
                d -= 1;
            }
            while m % 10 == 0 {
                m /= 10;
            }
            write!(f, "{m}")?;
        }
        Ok(())
    }
}

/// pdf_print_bp with pdfTeX's default three decimal digits.
fn print_bp(sp: i64) -> Real {
    Real(divide_scaled(sp, ONE_HUNDRED_BP, 5).0, 3)
}

#[derive(Default)]
struct Text {
    /// The short form of strings and numbers (NTPF 1.8).
    short: bool,
    font: Option<usize>,
    /// Inside a TJ's array.
    open_string: bool,
    /// The codes of the array's last string, not written yet.
    codes: Vec<u8>,
    line_x: i64,
    line_y: i64,
    advance: i64,
    /// NTPF 1.3: the font of the last glyph, the last Tf's name and size,
    /// and the text matrix's horizontal scale, in thousandths over 1000.
    current: Option<*const Font>,
    tf: Option<(u32, i64)>,
    scale: i32,
    /// NTPF 1.7: a fake space was the last thing set.
    fake: bool,
}

/// A font program for its /FlateDecode stream, which it has at level 0 too:
/// there, and in jobs without a level, as deflate.rs packs it.
pub(crate) fn pack_font(program: &[u8], level: u8) -> Vec<u8> {
    match level {
        0 => deflate::zlib(program),
        _ => miniz_oxide::deflate::compress_to_vec_zlib(program, level),
    }
}

/// `codes` as a string: hexadecimal or, when `short` and not longer, in
/// parentheses, with the escapes pdfTeX writes there: a backslash before
/// parentheses and backslashes, octal for all but printable ASCII.
fn write_string(out: &mut Vec<u8>, codes: &[u8], short: bool) {
    let length = |&code: &u8| match code {
        b'(' | b')' | b'\\' => 2,
        b' '..=b'~' => 1,
        _ => 4,
    };
    if short && codes.iter().map(length).sum::<usize>() <= 2 * codes.len() {
        out.push(b'(');
        for code in codes {
            match length(code) {
                1 => out.push(*code),
                2 => out.extend_from_slice(&[b'\\', *code]),
                _ => write!(out, "\\{code:03o}").unwrap(),
            }
        }
        out.push(b')');
    } else {
        out.push(b'<');
        for code in codes {
            write!(out, "{code:02X}").unwrap();
        }
        out.push(b'>');
    }
}

/// NTPF 1.7: whether a move by `distance` before a glyph of `font`, on the
/// same line, is a space between words. pdfTeX (measured): the font has an
/// interword space over 1 bp, and the distance is over that space, shrunk
/// as far as it goes, less 0.1 bp.
fn is_interword(font: &Font, distance: i64) -> bool {
    let parameter = |number| i64::from(font.parameter(number).unwrap_or(0));
    let (space, one_bp) = (parameter(2), i64::from(ONE_BP));
    space > one_bp && distance > (space - parameter(4) - one_bp / 10).max(0)
}

impl Text {
    fn new(short: bool) -> Self {
        Self { short, ..Self::default() }
    }

    fn number(&self, value: i64, digits: u32) -> Number {
        Number(value, digits, self.short)
    }

    /// Adds a character to the TJ, after a move by `adjustment`.
    fn show(&mut self, out: &mut Vec<u8>, code: u8, adjustment: i64, advance: i64) {
        if !self.open_string {
            out.push(b'[');
            self.open_string = true;
        }
        if adjustment != 0 {
            self.end_codes(out);
            write!(out, "{}", -adjustment).unwrap();
            self.advance += advance;
        }
        self.codes.push(code);
    }

    /// Writes the codes since the last move as a string.
    fn end_codes(&mut self, out: &mut Vec<u8>) {
        if !self.codes.is_empty() {
            write_string(out, &self.codes, self.short);
            self.codes.clear();
        }
    }

    fn glyph(
        &mut self,
        out: &mut Vec<u8>,
        index: usize,
        x: i64,
        y: i64,
        glyph: crate::layout::Glyph<'_>,
    ) {
        let new_text = self.font.is_none();
        if new_text {
            out.extend_from_slice(b"BT\n");
        }
        let (size_text, effective_size) = font_size(glyph.font);
        let size_text = self.number(size_text.0, size_text.1);
        if self.font != Some(index) {
            self.end_string(out);
            writeln!(out, "/F{} {size_text} Tf", index + 1).unwrap();
            self.font = Some(index);
        }

        // pdfTeX keeps the line origin and the accumulated advance in the
        // same integer raster as the numbers written to Td and TJ.
        let (mut adjustment, mut advance) =
            divide_scaled(x - self.line_x - self.advance, effective_size, 3);
        // pdf_begin_string: a vertical move under min_bp_val is none.
        let (dy, dy_sp) = if (y - self.line_y).abs() >= MIN_BP_VAL {
            divide_scaled(y - self.line_y, ONE_HUNDRED_BP, 5)
        } else {
            (0, 0)
        };
        if new_text || dy != 0 || adjustment.abs() >= 32_768 {
            self.end_string(out);
            let (dx, dx_sp) = divide_scaled(x - self.line_x, ONE_HUNDRED_BP, 5);
            writeln!(out, "{} {} Td", self.number(dx, 3), self.number(dy, 3)).unwrap();
            self.line_x += dx_sp;
            self.line_y += dy_sp;
            self.advance = 0;
            adjustment = 0;
            advance = 0;
        }
        self.show(out, glyph.code, adjustment, advance);

        // Every painted slot was validated against its font before this pass.
        let width = glyph
            .font
            .glyph(glyph.code)
            .expect("validated glyph metrics")
            .width;
        self.advance += divide_scaled(i64::from(width), effective_size, 4).1;
    }

    /// A glyph of a font with an NTPF 1.3 name: a new TJ at every change of
    /// font, Tf for a new name or size, and the text matrix scaled by an
    /// expanded font's (1000 + e) / 1000, with TJ moves in its units.
    fn glyph_named(
        &mut self,
        out: &mut Vec<u8>,
        named: FontName,
        origin: (i64, i64),
        x: i64,
        y: i64,
        glyph: crate::layout::Glyph<'_>,
        interword: bool,
    ) -> bool {
        let new_text = self.font.is_none();
        let fake = std::mem::take(&mut self.fake);
        if new_text {
            out.extend_from_slice(b"BT\n");
            self.font = Some(0);
        }
        let (size_text, effective_size) = font_size(glyph.font);
        let size_text = self.number(size_text.0, size_text.1);
        let key = font_key(glyph.font);
        if self.current != Some(key) {
            self.end_string(out);
            if self.tf != Some((named.name, effective_size)) {
                writeln!(out, "/F{} {size_text} Tf", named.name).unwrap();
                self.tf = Some((named.name, effective_size));
            }
            self.current = Some(key);
        }
        let scaled = |value: i64, scale: i32| round_xn_over_d(value, 1000, i64::from(1000 + scale));
        let unscaled = |value: i64, digits: i64, scale: i32| {
            let amount = round_xn_over_d(round_xn_over_d(effective_size, value.abs(), digits), i64::from(1000 + scale), 1000);
            if value < 0 { -amount } else { amount }
        };
        let distance = x - self.line_x - self.advance;
        let (mut adjustment, mut advance) = if self.scale == 0 {
            divide_scaled(distance, effective_size, 3)
        } else {
            let (adjustment, _) = divide_scaled(scaled(distance, self.scale), effective_size, 3);
            let advance = if adjustment.abs() < 32_768 { unscaled(adjustment, 1000, self.scale) } else { 0 };
            (adjustment, advance)
        };
        let (dy, dy_sp) = if (y - self.line_y).abs() >= MIN_BP_VAL {
            divide_scaled(y - self.line_y, ONE_HUNDRED_BP, 5)
        } else {
            (0, 0)
        };
        let moved = if adjustment.abs() < 32_768 { advance } else { distance };
        let space = interword && !new_text && !fake && dy == 0 && is_interword(glyph.font, moved);
        if space {
            // Where the last glyph ended, in the size of the next.
            self.end_string(out);
            writeln!(out, "/F0 {size_text} Tf\n( )Tj\n/F{} {size_text} Tf", named.name).unwrap();
        }
        if new_text || dy != 0 || adjustment.abs() >= 32_768 || named.expand != self.scale || space || fake {
            self.move_to(out, named.expand, origin, x, y, (dy, dy_sp));
            adjustment = 0;
            advance = 0;
        }
        self.show(out, glyph.code, adjustment, advance);
        let width = i64::from(glyph.font.glyph(glyph.code).expect("validated glyph metrics").width);
        self.advance += if self.scale == 0 {
            divide_scaled(width, effective_size, 4).1
        } else {
            let (amount, _) = divide_scaled(scaled(width, self.scale), effective_size, 4);
            unscaled(amount, 10_000, self.scale)
        };
        space
    }

    /// Starts a line of text at (x, y), `dy` below or above the last, with
    /// an expanded font's scale.
    fn move_to(&mut self, out: &mut Vec<u8>, expand: i32, origin: (i64, i64), x: i64, y: i64, (dy, dy_sp): (i64, i64)) {
        self.end_string(out);
        if expand != 0 || self.scale != 0 {
            // An absolute text matrix while either scale is not 1.
            let (tx, tx_sp) = divide_scaled(x - origin.0, ONE_HUNDRED_BP, 5);
            let (ty, ty_sp) = divide_scaled(y - origin.1, ONE_HUNDRED_BP, 5);
            writeln!(out, "{} 0 0 1 {} {} Tm", self.number(i64::from(1000 + expand), 3), self.number(tx, 3), self.number(ty, 3)).unwrap();
            self.line_x = origin.0 + tx_sp;
            self.line_y = origin.1 + ty_sp;
            self.scale = expand;
        } else {
            let (dx, dx_sp) = divide_scaled(x - self.line_x, ONE_HUNDRED_BP, 5);
            writeln!(out, "{} {} Td", self.number(dx, 3), self.number(dy, 3)).unwrap();
            self.line_x += dx_sp;
            self.line_y += dy_sp;
        }
        self.advance = 0;
    }

    /// NTPF 1.7: \pdffakespace, a space at (x, y) that moves nothing, in
    /// the size of the text before it or, first in a text object, 10pt.
    fn fake_space(&mut self, out: &mut Vec<u8>, origin: (i64, i64), x: i64, y: i64) {
        if self.font.is_none() {
            out.extend_from_slice(b"BT\n");
            self.font = Some(0);
        }
        let line = if (y - self.line_y).abs() >= MIN_BP_VAL { divide_scaled(y - self.line_y, ONE_HUNDRED_BP, 5) } else { (0, 0) };
        self.move_to(out, 0, origin, x, y, line);
        let size = self.tf.map_or(655_360, |(_, size)| size);
        writeln!(out, "/F0 {} Tf\n( )Tj", self.number(divide_scaled(size, ONE_HUNDRED_BP, 6).0, 4)).unwrap();
        self.current = None;
        self.tf = None;
        self.fake = true;
    }

    fn end_string(&mut self, out: &mut Vec<u8>) {
        if self.open_string {
            self.end_codes(out);
            out.extend_from_slice(b"]TJ\n");
            self.open_string = false;
        }
    }

    fn end(&mut self, out: &mut Vec<u8>) {
        if self.font.is_some() {
            self.end_string(out);
            out.extend_from_slice(b"ET\n");
            *self = Self::new(self.short);
        }
    }
}

/// A page's paper as write_document gives it: its own \pdfpagewidth and
/// origins in PDF mode, else the shipped box's.
/// \pdfsetmatrix's four numbers, or pdfTeX's "Unrecognized format".
pub(crate) fn set_matrix(text: &[u8]) -> Result<[f64; 4], PdfError> {
    let numbers = String::from_utf8_lossy(text);
    let parts: Vec<f64> = numbers.split_ascii_whitespace().map(str::parse).collect::<Result<_, _>>().map_err(|_| PdfError::SetMatrixFormat)?;
    <[f64; 4]>::try_from(parts).map_err(|_| PdfError::SetMatrixFormat)
}

/// An image's resource name: /Im⟨index⟩, or (NTPF 1.5) /Fm⟨index⟩.
fn image_name(image: &image::Image, index: i32) -> String {
    format!("{}{index}", if image.form_name { "Fm" } else { "Im" })
}

/// out_image: image `object` at `width` by `height` with its lower left
/// at (x, y), in sp from the stream's origin; None for an object that is
/// not an image.
/// A PDF page's Form is placed so that its box's lower-left corner
/// (x0, y0) lands on the reference point. pdfTeX mode subtracts the
/// corner in bp; XeTeX mode (`xetex`), as the XDV driver does, takes it
/// as points, i.e. subtracts x0·72/72.27 bp, each axis by its own scale.
pub(crate) fn image_placement(settings: &PdfSettings, object: i32, width: i32, height: i32, x: i64, y: i64, xetex: bool) -> Option<Vec<u8>> {
    let Some(PdfObject::Image { image, index, .. }) = settings.object(object) else {
        return None;
    };
    let (img_w, img_h) = if image.rotate == 90 || image.rotate == 270 {
        (image.height, image.width)
    } else {
        (image.width, image.height)
    };
    let text = match &image.kind {
        image::ImageKind::Pdf(pdf) => {
            let (orig_x, orig_y) = if xetex {
                (ext_xn_over_d(pdf.orig_x, 7200, 7227), ext_xn_over_d(pdf.orig_y, 7200, 7227))
            } else {
                (pdf.orig_x, pdf.orig_y)
            };
            format!(
                "q\n{} 0 0 {} {} {} cm\n",
                Real(i64::from(ext_xn_over_d(width, 1_000_000, img_w)), 6),
                Real(i64::from(ext_xn_over_d(height, 1_000_000, img_h)), 6),
                print_bp(x - i64::from(ext_xn_over_d(width, orig_x, img_w))),
                print_bp(y - i64::from(ext_xn_over_d(height, orig_y, img_h))),
            )
        }
        _ => format!(
            "q\n{} 0 0 {} {} {} cm\n",
            Real(i64::from(ext_xn_over_d(width, 1_000_000, ONE_HUNDRED_BP as i32)), 4),
            Real(i64::from(ext_xn_over_d(height, 1_000_000, ONE_HUNDRED_BP as i32)), 4),
            print_bp(x),
            print_bp(y),
        ),
    };
    let mut out = text.into_bytes();
    out.extend_from_slice(format!("/{} Do\nQ\n", image_name(image, *index)).as_bytes());
    Some(out)
}

pub(crate) fn page_paper(page: &Page<'_>) -> Result<Paper, PdfError> {
    let paper = match &page.pdf {
        Some(pdf) => Paper {
            width: pdf.page_width,
            height: pdf.page_height,
            horizontal_origin: pdf.h_origin,
            vertical_origin: pdf.v_origin,
        },
        None => Paper::shipped_box(),
    };
    paper.for_page(page)
}

fn pdf_coordinates(paper: Paper, h: i32, v: i32) -> (i64, i64) {
    (
        i64::from(h) + i64::from(paper.horizontal_origin),
        i64::from(paper.height) - i64::from(v) - i64::from(paper.vertical_origin),
    )
}

fn write_rule(content: &mut Vec<u8>, x: i64, y: i64, width: i32, height: i32, short: bool) {
    let bp = |sp: i64| Number(bp(sp, 3).0, 3, short);
    // Match pdfTeX's special handling of thin rules as butt-cap strokes.
    let w = bp(i64::from(width));
    let h = bp(i64::from(height));
    if height <= ONE_BP {
        let y = y + (i64::from(height) + 1) / 2;
        writeln!(
            content,
            "q 1 0 0 1 {} {} cm []0 d 0 J {h} w 0 0 m {w} 0 l S Q",
            bp(x),
            bp(y)
        )
        .unwrap();
    } else if width <= ONE_BP {
        let x = x + (i64::from(width) + 1) / 2;
        writeln!(
            content,
            "q 1 0 0 1 {} {} cm []0 d 0 J {w} w 0 0 m 0 {h} l S Q",
            bp(x),
            bp(y)
        )
        .unwrap();
    } else {
        writeln!(content, "{} {} {w} {h} re f", bp(x), bp(y)).unwrap();
    }
}

/// A number of a content stream: m/10^d, with trailing zeros dropped
/// (`Real`) when `short`, else with all d decimals (`Decimal`).
struct Number(i64, u32, bool);

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.2 { Real(self.0, self.1).fmt(f) } else { Decimal(self.0, self.1).fmt(f) }
    }
}

struct Decimal(i64, u32);

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 < 0 {
            f.write_str("-")?;
        }
        let value = self.0.unsigned_abs();
        let base = 10_u64.pow(self.1);
        write!(
            f,
            "{}.{:0>width$}",
            value / base,
            value % base,
            width = self.1 as usize
        )
    }
}

// pdfTeX WEB divide_scaled. Return the rounded decimal integer and the
// corresponding amount in scaled points used by its text-position state.
fn divide_scaled(value: i64, divisor: i64, digits: u32) -> (i64, i64) {
    let factor = 10_i64.pow(digits);
    let positive = value.abs();
    let numerator = positive * factor;
    let rounded = (numerator + divisor / 2) / divisor;
    let remainder = numerator - rounded * divisor;
    let sign = value.signum();
    (sign * rounded, sign * (positive - remainder / factor))
}

/// x·n/d rounded half away from zero, for d > 0 and n ≥ 0 (TeX's
/// rounding of a scaled product).
pub(crate) fn round_xn_over_d(x: i64, n: i64, d: i64) -> i64 {
    let product = i128::from(x.abs()) * i128::from(n);
    let (mut quotient, remainder) = (product / i128::from(d), product % i128::from(d));
    if 2 * remainder >= i128::from(d) {
        quotient += 1;
    }
    (quotient as i64) * x.signum()
}

fn font_size(font: &Font) -> (Decimal, i64) {
    let (text, actual_size) = divide_scaled(i64::from(font.size), ONE_HUNDRED_BP, 6);
    (Decimal(text, 4), actual_size)
}

fn bp(sp: i64, digits: u32) -> Decimal {
    Decimal(divide_scaled(sp, ONE_HUNDRED_BP, digits + 2).0, digits)
}

pub(crate) struct Pdf {
    data: Vec<u8>,
    /// The most bytes `data` can have.
    most: u64,
    offsets: Vec<Option<usize>>,
    /// Numbers the job assigned, taken by `reserve` before new ones.
    preset: std::collections::VecDeque<usize>,
    /// Numbers never written are free (NTPF 1.1), not an error.
    free_gaps: bool,
    /// An image's numbers its writing left for the objects it refers to.
    spare: Vec<usize>,
    /// NTPF 1.4: the alpha group, until it is written.
    pub(crate) alpha_group: Option<usize>,
    /// NTPF 1.8: None in earlier jobs and in XeTeX mode's part.
    format: Option<FileFormat>,
    packed: Option<Arc<Mutex<packed::PackedStreams>>>,
    /// At a level above 0: the bytes this render unpacked to compress them,
    /// and the pictures counted in them.
    unpacked: u64,
    unpacked_pictures: std::collections::HashSet<packed::PictureKey>,
}

/// How many times the PDF's ceiling a render may unpack to compress it.
const UNPACKED: u64 = 16;

/// What a compressed stream's dictionary has more than a plain one's.
const FLATE: &str = "/Filter /FlateDecode ";

/// Whether dictionary entries of the job may name a filter; a name can have
/// any of its characters as `#` and two hexadecimal digits.
fn names_filter(attr: &[u8]) -> bool {
    let hex = |at: usize| attr.get(at).and_then(|&byte| char::from(byte).to_digit(16));
    let mut plain = Vec::with_capacity(attr.len());
    let mut at = 0;
    while let Some(&byte) = attr.get(at) {
        match (byte, hex(at + 1), hex(at + 2)) {
            (b'#', Some(high), Some(low)) => {
                plain.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                plain.push(byte);
                at += 1;
            }
        }
    }
    [b"/Filter".as_slice(), b"/DecodeParms"].iter().any(|key| plain.windows(key.len()).any(|window| window == *key))
}

impl Pdf {
    fn new(format: Option<FileFormat>) -> Self {
        let (major, minor) = format.map_or((1, 5), |format| format.version);
        let mut header = format!("%PDF-{major}.{minor}\n").into_bytes();
        header.extend_from_slice(b"%\xD0\xD4\xC5\xD8\n");
        Self { format, ..Self::with_header(&header) }
    }

    fn with_header(header: &[u8]) -> Self {
        Self {
            data: header.to_vec(),
            most: MAX_PDF,
            offsets: Vec::new(),
            preset: std::collections::VecDeque::new(),
            free_gaps: false,
            spare: Vec::new(),
            alpha_group: None,
            format: None,
            packed: None,
            unpacked: 0,
            unpacked_pictures: std::collections::HashSet::new(),
        }
    }

    /// The level of the font programs (pack_font): the job's, or 0.
    pub(crate) fn font_level(&self) -> u8 {
        self.format.map_or(0, |format| format.level)
    }

    /// `data` compressed at the job's level, if that makes the file shorter.
    fn pack(&self, data: &[u8]) -> Option<Arc<[u8]>> {
        let level = self.format?.level;
        // Two bytes of header, one block, four of checksum.
        if level == 0 || data.len() <= FLATE.len() + 8 {
            return None;
        }
        // miniz_oxide's levels are zlib's. deflate.rs has no levels, and its output is a quarter longer for a page of text.
        let pack = |data: &[u8]| {
            let packed = miniz_oxide::deflate::compress_to_vec_zlib(data, level);
            (packed.len() + FLATE.len() < data.len()).then_some(packed)
        };
        match self.packed.as_ref().and_then(|packed| packed.lock().ok()) {
            Some(mut packed) => packed.of(data, pack),
            None => pack(data).map(Arc::from),
        }
    }

    fn reserve(&mut self) -> usize {
        // A number already written is never given again (NTPF 1.4).
        while let Some(number) = self.preset.pop_front() {
            if !self.is_written(number) {
                return number;
            }
        }
        self.offsets.push(None);
        self.offsets.len()
    }

    pub(crate) fn is_written(&self, id: usize) -> bool {
        id >= 1 && self.offsets.get(id - 1).is_some_and(Option::is_some)
    }

    /// NTPF 1.4: the alpha group, once, the first time an image with an
    /// alpha channel is written (after its SMask) or a written page names it.
    pub(crate) fn write_alpha_group(&mut self) -> Result<(), PdfError> {
        match self.alpha_group.take() {
            Some(group) if !self.is_written(group) => {
                self.object_bytes(group, b"%PTEX Group needed for transparent pngs\n<</Type/Group /S/Transparency /CS/DeviceRGB /I true>>")
            }
            _ => Ok(()),
        }
    }

    /// Refuses `more` bytes before memory is taken for a PDF too large.
    pub(crate) fn room(&self, more: usize) -> Result<(), PdfError> {
        if more > self.left() {
            return Err(PdfError::SizeLimit);
        }
        Ok(())
    }

    /// How many bytes one picture or page may unpack to, to be compressed: a
    /// small file can unpack to gigabytes. Each has the PDF's ceiling, and
    /// all of a render together `UNPACKED` times as much.
    fn left_unpacked(&self) -> usize {
        let all = self.most.saturating_mul(UNPACKED).saturating_sub(self.unpacked);
        usize::try_from(self.most.min(all)).unwrap_or(usize::MAX)
    }

    /// Counts `size` bytes before they are unpacked.
    fn unpack(&mut self, size: usize) -> Result<(), PdfError> {
        if size > self.left_unpacked() {
            return Err(PdfError::SizeLimit);
        }
        self.unpacked += size as u64;
        Ok(())
    }

    /// `unpack` for a picture, the first time it is written, kept from an
    /// earlier render or not: so no render depends on another.
    /// Says whether it is the first time.
    fn unpack_picture(&mut self, key: packed::PictureKey, size: usize) -> Result<bool, PdfError> {
        let first = self.unpacked_pictures.insert(key);
        if first {
            self.unpack(size)?;
        }
        Ok(first)
    }

    /// The bytes the PDF can still take.
    pub(crate) fn left(&self) -> usize {
        self.most.saturating_sub(self.data.len() as u64) as usize
    }

    fn start(&mut self, id: usize) -> Result<(), PdfError> {
        let offset = id.checked_sub(1).and_then(|index| self.offsets.get_mut(index)).ok_or(PdfError::SizeLimit)?;
        if offset.replace(self.data.len()).is_some() {
            return Err(PdfError::SizeLimit);
        }
        writeln!(self.data, "{id} 0 obj").unwrap();
        Ok(())
    }

    fn object(&mut self, id: usize, content: &str) -> Result<(), PdfError> {
        self.start(id)?;
        writeln!(self.data, "{content}\nendobj").unwrap();
        Ok(())
    }

    fn object_bytes(&mut self, id: usize, content: &[u8]) -> Result<(), PdfError> {
        self.room(content.len())?;
        self.start(id)?;
        self.data.extend_from_slice(content);
        self.data.extend_from_slice(b"\nendobj\n");
        Ok(())
    }

    fn stream(&mut self, id: usize, attributes: &str, parts: &[&[u8]]) -> Result<(), PdfError> {
        let len: usize = parts.iter().map(|part| part.len()).sum();
        self.room(len)?;
        self.start(id)?;
        writeln!(self.data, "<< {attributes}/Length {len} >>\nstream").unwrap();
        for part in parts {
            self.data.extend_from_slice(part);
        }
        self.data.extend_from_slice(b"\nendstream\nendobj\n");
        Ok(())
    }

    /// A stream that the backend makes itself: compressed as the job's
    /// level says (NTPF 1.8). `stream` and `raw_stream` write data as given.
    fn own_stream(&mut self, id: usize, data: &[u8]) -> Result<(), PdfError> {
        match self.pack(data) {
            Some(packed) => {
                self.stream(id, FLATE, &[&packed])
            }
            None => self.stream(id, "", &[data]),
        }
    }

    /// own_stream with the entries `head`, as raw_stream takes them. The
    /// job's text among them, `attr`, can name a filter: never a second one.
    pub(crate) fn own_raw_stream(&mut self, id: usize, mut head: Vec<u8>, attr: &[u8], data: &[u8]) -> Result<(), PdfError> {
        match self.pack(data).filter(|_| !names_filter(attr)) {
            Some(packed) => {
                head.extend_from_slice(b"/Filter /FlateDecode\n");
                self.raw_stream(id, &head, &packed)
            }
            None => self.raw_stream(id, &head, data),
        }
    }

    /// A stream object whose dictionary entries `head` (each ended by a
    /// newline) come before its /Length.
    pub(crate) fn raw_stream(&mut self, id: usize, head: &[u8], body: &[u8]) -> Result<(), PdfError> {
        self.room(head.len() + body.len())?;
        self.start(id)?;
        self.data.extend_from_slice(b"<<\n");
        self.data.extend_from_slice(head);
        writeln!(self.data, "/Length {}\n>>\nstream", body.len()).unwrap();
        self.data.extend_from_slice(body);
        self.data.extend_from_slice(b"\nendstream\nendobj\n");
        Ok(())
    }

    /// raw_stream for `length` bytes the caller adds to the data given.
    pub(crate) fn open_stream(&mut self, id: usize, head: &[u8], length: usize) -> Result<&mut Vec<u8>, PdfError> {
        self.room(head.len().saturating_add(length))?;
        self.start(id)?;
        self.data.extend_from_slice(b"<<\n");
        self.data.extend_from_slice(head);
        writeln!(self.data, "/Length {length}\n>>\nstream").unwrap();
        self.data.reserve(length);
        Ok(&mut self.data)
    }

    pub(crate) fn close_stream(&mut self) {
        self.data.extend_from_slice(b"\nendstream\nendobj\n");
    }

    fn finish(mut self, root: usize, info: Option<usize>, trailer: &str) -> Result<Vec<u8>, PdfError> {
        let xref = self.data.len();
        if xref as u64 > MAX_PDF {
            return Err(PdfError::SizeLimit);
        }
        let size = self.offsets.len() + 1;
        write!(self.data, "xref\n0 {size}\n0000000000 65535 f \n").unwrap();
        for offset in self.offsets {
            match offset {
                Some(offset) => writeln!(self.data, "{offset:010} 00000 n ").unwrap(),
                None if self.free_gaps => self.data.extend_from_slice(b"0000000000 65535 f \n"),
                None => return Err(PdfError::SizeLimit),
            }
        }
        write!(
            self.data,
            "trailer\n<< /Size {size} /Root {root} 0 R{}{trailer} >>\nstartxref\n{xref}\n%%EOF\n",
            info.map_or_else(String::new, |info| format!(" /Info {info} 0 R")),
        )
        .unwrap();
        Ok(self.data)
    }
}
